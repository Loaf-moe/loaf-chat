//! A stored session that didn't restore: the sign-in page says why.

use gpui::{Pixels, ScrollDelta, ScrollEvent, Size, TestAppContext, VisualTestContext, point, px, size};
use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::session::{BrowserError, EmptyFields, PasswordError, Refusal, RestoreError};
use loaf_desktop::messages;
use serde_json::json;
use url::Url;

use crate::support::{
    Homeserver, Ports, REDIRECT, bounds, button, click, error, error_banner, field, is_shown, matrix_error, open_app,
    text, type_into, wait_for, wait_until,
};

/// The window's smallest size.
const SMALLEST: Size<Pixels> = size(px(760.0), px(520.0));
/// The room above and below a column taller than the window.
const SPACE_3: Pixels = px(12.0);
/// A keychain failure long enough that the password form under it is
/// taller than the smallest window.
const LONG_KEYCHAIN_FAILURE: &str = "The user name or passphrase you entered is not correct, so the login keychain at ~/Library/Keychains/login.keychain-db stayed locked and loaf couldn't read the saved session";

/// The label of the banner for a stored session that didn't restore for
/// `error`.
fn restore_banner(error: &RestoreError) -> String {
    let messages::BannerText { title, body } = messages::BannerText::for_restore(error);
    error_banner(&title, &body)
}

/// The banner's label for a stored session whose sync won't set up, with
/// the core's words for why.
fn sync_setup() -> String {
    error_banner(
        messages::COULDNT_RESTORE_SESSION,
        "Couldn't set up sync on the account's store: the store wouldn't answer: a test broke the store here.",
    )
}

/// The banner's label for a keychain that was locked at launch.
fn locked() -> String {
    restore_banner(&RestoreError::SecretStore(SecretStoreError::Unavailable))
}

/// The banner's label for an unreadable stored session.
fn unreadable() -> String {
    error_banner(
        messages::COULDNT_RESTORE_SESSION,
        "The saved session is unreadable: the text is cut short at line 1, column 1.",
    )
}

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
    wait_for(cx, &button(&messages::continue_with("GitHub")));
    assert!(is_shown(cx, &locked()));
    cx
}

/// Fails unless the banner labelled `banner` sits above the page's title.
#[track_caller]
fn assert_above_title(cx: &mut VisualTestContext, banner: &str, server: &Homeserver) {
    let title = text(&messages::sign_in_to(&server.name()));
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
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(is_shown(cx, &locked()));
    assert_above_title(cx, &locked(), &server);

    click(cx, &button(messages::USE_ANOTHER_SERVER));
    wait_for(cx, &field(messages::SERVER));
    assert!(is_shown(cx, &locked()));

    click(cx, &button(&messages::back_to(&server.address())));
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    click(cx, &button(messages::USE_A_PASSWORD));
    wait_for(cx, &button(messages::SIGN_IN));
    assert!(is_shown(cx, &locked()));
    assert_above_title(cx, &locked(), &server);
}

#[gpui::test]
fn an_unreadable_session_shows_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    ports.corrupt_stored_session();
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(is_shown(cx, &unreadable()));
}

#[gpui::test]
fn a_first_launch_shows_no_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert_title_first(cx, &text(&messages::sign_in_to(&server.name())));
}

#[gpui::test]
fn signing_in_and_out_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    ports.corrupt_stored_session();
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(is_shown(cx, &unreadable()));
    click(cx, &button(messages::USE_A_PASSWORD));
    wait_for(cx, &button(messages::SIGN_IN));
    type_into(cx, messages::USERNAME, "alice");
    type_into(cx, messages::PASSWORD, "pw");
    click(cx, &button(messages::SIGN_IN));
    wait_for(cx, &button(messages::SIGN_OUT));
    click(cx, &button(messages::SIGN_OUT));
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(!is_shown(cx, &unreadable()));
    assert_title_first(cx, &text(&messages::sign_in_to(&server.name())));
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
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    click(cx, &button(messages::USE_A_PASSWORD));
    wait_for(cx, &button(messages::SIGN_IN));
    assert!(is_shown(cx, &sync_setup()));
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
    let title = text(&messages::sign_in_to(&server.name()));
    let (username, password) = (field(messages::USERNAME), field(messages::PASSWORD));
    for label in [
        sync_setup(),
        title,
        format!("{username} label"),
        username,
        format!("{password} label"),
        password,
        button(messages::SIGN_IN),
        button(messages::BACK),
    ] {
        assert_inside_window(cx, &label);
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
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    click(cx, &button(messages::USE_A_PASSWORD));
    wait_for(cx, &button(messages::SIGN_IN));
    let banner = restore_banner(&RestoreError::SecretStore(SecretStoreError::Other {
        message: LONG_KEYCHAIN_FAILURE.to_owned(),
    }));
    assert_eq!(bounds(cx, "sign-in column").top(), SPACE_3);
    assert_inside_window(cx, &banner);

    let position = bounds(cx, "sign-in column").center();
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-100_000.0))),
        ..ScrollEvent::default()
    });
    cx.run_until_parked();
    assert_inside_window(cx, &button(messages::BACK));
    assert_eq!(bounds(cx, "sign-in column").bottom(), SMALLEST.height - SPACE_3);
}

#[gpui::test]
fn a_refused_password_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let refused = matrix_error(400, "M_UNKNOWN", json!({}));
    ports.block_on(server.mount_password_answer("alice", "nope", refused));
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, &button(messages::USE_A_PASSWORD));
    wait_for(cx, &button(messages::SIGN_IN));
    assert!(is_shown(cx, &locked()));
    type_into(cx, messages::USERNAME, "alice");
    type_into(cx, messages::PASSWORD, "nope");
    click(cx, &button(messages::SIGN_IN));
    // The mock server's words for the refusal.
    let refusal = PasswordError::Refused(Refusal {
        code: "M_UNKNOWN".to_owned(),
        message: "no".to_owned(),
    });
    wait_for(
        cx,
        &error_banner(
            messages::COULDNT_SIGN_IN,
            &messages::password_error(&server.name(), "alice", &refusal),
        ),
    );
    assert!(!is_shown(cx, &locked()));
}

#[gpui::test]
fn empty_fields_leave_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, &button(messages::USE_A_PASSWORD));
    wait_for(cx, &button(messages::SIGN_IN));
    click(cx, &button(messages::SIGN_IN));
    let empty = PasswordError::Empty(EmptyFields::Both);
    wait_for(cx, &error(&messages::password_error(&server.name(), "", &empty)));
    assert!(is_shown(cx, &locked()));
}

#[gpui::test]
fn a_cancelled_browser_sign_in_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.browser.hold();
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, &button(&messages::continue_with("GitHub")));
    wait_until(cx, |_| ports.browser.pages_opened() == 1);
    // Core cleared the restore error when the attempt started.
    wait_until(cx, |cx| !is_shown(cx, &locked()));
    click(cx, &button(messages::CANCEL));
    wait_for(cx, &button(&messages::continue_with("GitHub")));
    assert!(!is_shown(cx, &locked()));
}

#[gpui::test]
fn a_closed_browser_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.browser.answer_next(|_| Err(AuthBrowserError::Cancelled));
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, &button(&messages::continue_with("GitHub")));
    wait_until(cx, |cx| {
        ports.browser.pages_opened() == 1 && is_shown(cx, &button(&messages::continue_with("GitHub")))
    });
    assert!(!is_shown(cx, &locked()));
}

#[gpui::test]
fn a_failed_browser_sign_in_clears_the_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.browser.answer_next(|_| Ok(Url::parse(REDIRECT).unwrap()));
    let cx = open_with_locked_keychain(cx, &ports, &server);
    click(cx, &button(&messages::continue_with("GitHub")));
    let cause = messages::browser_error(&server.name(), "GitHub", &BrowserError::ProviderDidntFinish).unwrap();
    wait_for(cx, &error_banner(messages::COULDNT_SIGN_IN, &cause));
    assert!(!is_shown(cx, &locked()));
}
