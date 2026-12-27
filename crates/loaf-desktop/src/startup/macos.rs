//! Startup on macOS.

use std::env::home_dir;
use std::path::PathBuf;

use gpui::{App, Application, Context, TitlebarOptions, Window, WindowOptions, px};

use super::refocus;
use crate::identity::{APP_NAME, BUNDLE_ID};
use crate::platform::system_settings::SystemAppearance;
use crate::ui::motion;

/// The OS in the name the session's device gets on the homeserver.
pub(super) const OS_NAME: &str = "macOS";

/// Where the app keeps the Matrix store and its logs.
pub(super) fn data_dir() -> PathBuf {
    home_dir()
        .unwrap_or_default()
        .join("Library/Application Support")
        .join(BUNDLE_ID)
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

/// The system's appearance as known when the window opens.
pub(super) const fn system_appearance_at_launch() -> SystemAppearance {
    SystemAppearance::Window
}

/// Nothing to follow: the window reports the system's appearance itself.
pub(super) const fn follow_system(_cx: &mut App) {}

/// Has the system's reduced motion followed for as long as `cx`'s view
/// lives.
pub(super) fn follow_window<V>(window: &mut Window, cx: &mut Context<V>)
where
    V: 'static,
{
    motion::follow_reduced_motion(window, cx);
}

/// Brings the app to the front.
pub(super) fn activate(cx: &mut App) {
    cx.activate(true);
}

/// macOS keeps one copy running itself, and hands it each later launch.
pub(super) const fn claim_instance() -> Option<Launches> {
    Some(Launches)
}

/// Brings the window forward at each later launch, as macOS hands it over.
pub(super) fn refocus_on_reopen(application: &Application) {
    application.on_reopen(refocus);
}

/// Later launches of the app, as macOS hands them over.
pub(super) struct Launches;

impl Launches {
    /// Nothing more once the app runs.
    #[expect(
        clippy::unused_self,
        reason = "called as Linux's, which listens for later launches once it runs"
    )]
    pub(super) const fn on_run(self, _cx: &mut App) {}
}
