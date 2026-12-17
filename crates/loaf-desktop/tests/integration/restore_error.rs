//! A stored session that didn't restore: the sign-in page says why.

use gpui::{Bounds, Pixels, ScrollDelta, ScrollEvent, Size, TestAppContext, VisualTestContext, point, px, size};
use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::ports::secret_store::SecretStoreError;
use serde_json::json;
use url::Url;

use crate::support::{
    Homeserver, Ports, REDIRECT, click, is_shown, matrix_error, open_app, type_into, wait_for, wait_until,
};

/// The window's smallest size.
const SMALLEST: Size<Pixels> = size(px(760.0), px(520.0));
/// The room above and below a column taller than the window.
const SPACE_3: Pixels = px(12.0);
/// The banner's label for a stored session whose sync won't set up.
const SYNC_SETUP: &str = "error: couldn't restore your session Couldn't set up sync on the account's store: the store holds loaf.test.fail_sync_setup. Reopen loaf to try again. Any sign-in attempt erases this device's data and encryption keys.";

/// What the banner ends with when this device's data stays.
const KEPT: &str = "Reopen loaf to try again. Any sign-in attempt erases this device's data and encryption keys.";
/// The banner's label for a keychain that was locked at launch.
const LOCKED: &str = "error: couldn't restore your session Your keychain is locked or not running. Reopen loaf to try again. Any sign-in attempt erases this device's data and encryption keys.";
/// A keychain failure long enough that the password form under it is
/// taller than the smallest window.
const LONG_KEYCHAIN_FAILURE: &str = "The user name or passphrase you entered is not correct, so the login keychain at ~/Library/Keychains/login.keychain-db stayed locked and loaf couldn't read the saved session";
/// The banner's label for an unreadable stored session.
const UNREADABLE: &str = "error: couldn't restore your session The saved session is unreadable: the text is cut short at line 1, column 1. Its data was deleted from this device. Sign in again.";

/// A server with two browser sign-ins and password, which takes alice and
/// lets her sign out.
fn start_server(ports: &Ports) -> Homeserver {
    ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_sso_and_password_flows().await;
        server.mount_password_login("alice", "pw").await;
        server.mount_logout().await;
        server
    })
}

/// Launches with alice's session stored and the keychain locked, on the
/// server's ways in.
fn open_with_locked_keychain(
    cx: &mut TestAppContext,
    ports: &Ports,
    server: &Homeserver,
) -> &'static mut VisualTestContext {
    ports.store_session(server);
    ports.secrets.fail_next_get();
    let cx = open_app(cx, ports, server.address());
    wait_for(cx, "button continue with GitHub");
    assert!(is_shown(cx, LOCKED));
    cx
}

/// The bounds of the element labelled `label`.
fn bounds(cx: &mut VisualTestContext, label: &str) -> Bounds<Pixels> {
    cx.debug_bounds(Box::leak(label.to_owned().into_boxed_str()))
        .unwrap_or_else(|| panic!("nothing labelled {label:?}"))
}

/// Fails unless the banner labelled `banner` sits above the page's title.
#[track_caller]
fn assert_above_title(cx: &mut VisualTestContext, banner: &str, server: &Homeserver) {
    let title = format!("text sign in to {}", server.name());
    assert!(bounds(cx, banner).bottom() < bounds(cx, &title).top());
}

/// Fails unless the page's title is the first thing in the column.
#[track_caller]
fn assert_title_first(cx: &mut VisualTestContext, title: &str) {
    assert_eq!(bounds(cx, title).top(), bounds(cx, "sign-in column").top());
}

#[gpui::test]
fn a_secret_store_error_stays_on_every_page(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    ports.secrets.fail_next_get();
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use a password");
    assert!(is_shown(cx, LOCKED));
    assert_above_title(cx, LOCKED, &server);

    click(cx, "button use another server");
    wait_for(cx, "field server");
    assert!(is_shown(cx, LOCKED));

    click(cx, &format!("button back to {}", server.address()));
    wait_for(cx, "button use a password");
    click(cx, "button use a password");
    wait_for(cx, "button sign in");
    assert!(is_shown(cx, LOCKED));
    assert_above_title(cx, LOCKED, &server);
}

#[gpui::test]
fn an_unreadable_session_says_its_data_was_deleted(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    ports.corrupt_stored_session();
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use a password");
    assert!(is_shown(cx, UNREADABLE));
}

#[gpui::test]
fn a_first_launch_shows_no_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use a password");
    assert_title_first(cx, &format!("text sign in to {}", server.name()));
}

#[gpui::test]
fn signing_in_and_out_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    ports.corrupt_stored_session();
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use a password");
    assert!(is_shown(cx, UNREADABLE));
    click(cx, "button use a password");
    wait_for(cx, "button sign in");
    type_into(cx, "username", "alice");
    type_into(cx, "password", "pw");
    click(cx, "button sign in");
    wait_for(cx, "button sign out");
    click(cx, "button sign out");
    wait_for(cx, "button use a password");
    assert!(!is_shown(cx, UNREADABLE));
    assert_title_first(cx, &format!("text sign in to {}", server.name()));
}

/// Opens the password form in a window of the smallest size, with the
/// restore banner of a session whose sync won't set up above it.
fn open_smallest_password_form(
    cx: &mut TestAppContext,
    ports: &Ports,
    server: &Homeserver,
) -> &'static mut VisualTestContext {
    ports.store_session_that_wont_sync(server);
    let cx = open_app(cx, ports, server.address());
    cx.simulate_resize(SMALLEST);
    wait_for(cx, "button use a password");
    click(cx, "button use a password");
    wait_for(cx, "button sign in");
    assert!(is_shown(cx, SYNC_SETUP));
    assert_eq!(cx.update(|window, _| window.viewport_size()), SMALLEST);
    cx
}

/// Fails unless the element labelled `label` is wholly inside the window.
#[track_caller]
fn assert_inside_window(cx: &mut VisualTestContext, label: &str) {
    let element = bounds(cx, label);
    assert!(
        element.top() >= px(0.0) && element.bottom() <= SMALLEST.height,
        "{label}: {element:?}"
    );
    assert!(
        element.left() >= px(0.0) && element.right() <= SMALLEST.width,
        "{label}: {element:?}"
    );
}

#[gpui::test]
fn the_banner_and_the_password_form_fit_the_smallest_window(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_smallest_password_form(cx, &ports, &server);
    let title = format!("text sign in to {}", server.name());
    for label in [
        SYNC_SETUP,
        title.as_str(),
        "field username label",
        "field username",
        "field password label",
        "field password",
        "button sign in",
        "button back",
    ] {
        assert_inside_window(cx, label);
    }
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "two pixel positions in a small window")]
fn a_column_taller_than_the_window_scrolls_to_its_last_button(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    ports.secrets.fail_next_get_with(SecretStoreError::Other {
        message: LONG_KEYCHAIN_FAILURE.to_owned(),
    });
    let cx = open_app(cx, &ports, server.address());
    cx.simulate_resize(SMALLEST);
    wait_for(cx, "button use a password");
    click(cx, "button use a password");
    wait_for(cx, "button sign in");
    let banner = format!("error: couldn't restore your session Your keychain failed: {LONG_KEYCHAIN_FAILURE}. {KEPT}");
    assert_eq!(bounds(cx, "sign-in column").top(), SPACE_3);
    assert_inside_window(cx, &banner);

    let position = bounds(cx, "sign-in column").center();
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-100_000.0))),
        ..ScrollEvent::default()
    });
    cx.run_until_parked();
    assert_inside_window(cx, "button back");
    assert_eq!(bounds(cx, "sign-in column").bottom(), SMALLEST.height - SPACE_3);
}

#[gpui::test]
fn a_refused_password_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let refused = matrix_error(400, "M_UNKNOWN", json!({}));
    ports.block_on(server.mount_password_answer("alice", "nope", refused));
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, "button use a password");
    wait_for(cx, "button sign in");
    assert!(is_shown(cx, LOCKED));
    type_into(cx, "username", "alice");
    type_into(cx, "password", "nope");
    click(cx, "button sign in");
    wait_for(
        cx,
        &format!(
            "error: couldn't sign in {} refused the sign-in: no (M_UNKNOWN).",
            server.name()
        ),
    );
    assert!(!is_shown(cx, LOCKED));
}

#[gpui::test]
fn empty_fields_leave_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, "button use a password");
    wait_for(cx, "button sign in");
    click(cx, "button sign in");
    wait_for(cx, "error: Enter your username and password.");
    assert!(is_shown(cx, LOCKED));
}

#[gpui::test]
fn a_cancelled_browser_sign_in_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.browser.hold();
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, "button continue with GitHub");
    wait_until(cx, |_| ports.browser.pages_opened() == 1);
    // The attempt wiped the stored session before it opened the browser.
    wait_until(cx, |cx| !is_shown(cx, LOCKED));
    click(cx, "button cancel");
    wait_for(cx, "button continue with GitHub");
    assert!(!is_shown(cx, LOCKED));
}

#[gpui::test]
fn a_closed_browser_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.browser.answer_next(|_| Err(AuthBrowserError::Cancelled));
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, "button continue with GitHub");
    wait_until(cx, |cx| {
        ports.browser.pages_opened() == 1 && is_shown(cx, "button continue with GitHub")
    });
    assert!(!is_shown(cx, LOCKED));
}

#[gpui::test]
fn a_failed_browser_sign_in_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.browser.answer_next(|_| Ok(Url::parse(REDIRECT).unwrap()));
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, "button continue with GitHub");
    wait_for(cx, "error: couldn't sign in GitHub didn't finish signing you in.");
    assert!(!is_shown(cx, LOCKED));
}
