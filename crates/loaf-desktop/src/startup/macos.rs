//! Startup on macOS: the data folder, the window's options, and a later
//! launch handed over by the system.

use std::env::home_dir;
use std::path::PathBuf;

use gpui::{App, Application, TitlebarOptions, WindowOptions, px};

use super::refocus;
use crate::identity::{APP_NAME, BUNDLE_ID};

/// The OS in the name the session's device gets on the homeserver.
pub(super) const OS_NAME: &str = "macOS";

/// Where the app keeps the Matrix store and its logs.
pub(super) fn data_dir() -> PathBuf {
    home_dir()
        .unwrap_or_default()
        .join("Library/Application Support")
        .join(BUNDLE_ID)
}

/// Later launches of the app: macOS keeps one copy running and hands it each.
pub(super) struct Launches;

/// This run's later launches. macOS starts no second copy, so there always are.
#[expect(
    clippy::unnecessary_wraps,
    reason = "called as Linux's and Windows's, which have none when a copy is already running"
)]
pub(super) const fn claim_launches() -> Option<Launches> {
    Some(Launches)
}

/// Nothing: the calls engine names the TLS backend of its connections.
pub(super) const fn choose_tls_backend() {}

/// Brings the window forward at each later launch: macOS hands a second
/// launch to the running app.
pub(super) fn refocus_on_reopen(application: &Application) {
    application.on_reopen(refocus);
}

/// Nothing once the app runs: [`refocus_on_reopen`] hears of each launch.
pub(super) const fn refocus_on_launch(_launches: Launches, _cx: &mut App) {}

/// Brings the app to the front.
pub(super) fn activate_app(cx: &App) {
    cx.activate(true);
}

/// The window's options: the title bar has the window's name, nothing
/// drawn, and the traffic lights over the page.
pub(super) fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            appears_transparent: true,
            traffic_light_position: Some(gpui::point(px(16.0), px(16.0))),
        }),
        ..WindowOptions::default()
    }
}
