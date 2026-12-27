//! Startup on Linux, on X11 and Wayland alike.

/// The desktop's settings through the settings portal.
#[cfg(feature = "portal")]
mod portal;
#[cfg(feature = "portal")]
pub(super) use self::portal::{follow_system, system_appearance_at_launch};

use std::env::{home_dir, var_os};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gpui::{App, Application, Context, TitlebarOptions, Window, WindowDecorations, WindowOptions};
use tokio::sync::mpsc::UnboundedReceiver;

use super::refocus;
use crate::identity::{APP_NAME, BUNDLE_ID};
#[cfg(not(feature = "portal"))]
use crate::platform::system_settings::{SystemAppearance, Unavailable};
use crate::single_instance::{self, Claim};

/// The OS in the name the session's device gets on the homeserver.
pub(super) const OS_NAME: &str = "Linux";

/// Where the app keeps the Matrix store and its logs.
pub(super) fn data_dir() -> PathBuf {
    linux_data_dir(var_os("XDG_DATA_HOME"), home_dir())
}

/// `$XDG_DATA_HOME/moe.loaf.chat`, or `~/.local/share/moe.loaf.chat` when
/// it's unset or relative (the XDG spec says to ignore a relative one).
fn linux_data_dir(xdg_data_home: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    xdg_data_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))
        .unwrap_or_default()
        .join(BUNDLE_ID)
}

/// Where the running copy listens for later launches: `$XDG_RUNTIME_DIR`,
/// or the data folder when that's unset or relative.
fn socket_path(runtime_dir: Option<OsString>, data_dir: &Path) -> PathBuf {
    runtime_dir
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map_or_else(
            || data_dir.join("instance.sock"),
            |dir| dir.join(format!("{BUNDLE_ID}.sock")),
        )
}

/// The window's options: the title bar has the window's name.
pub(super) fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..TitlebarOptions::default()
        }),
        // The Wayland app id and X11 class, which the desktop entry
        // `moe.loaf.chat.desktop` is named after.
        app_id: Some(BUNDLE_ID.to_owned()),
        // What the compositor grants decides the chrome (`ui::window_chrome::WindowChrome`).
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    }
}

/// The system's appearance as known when the window opens: nothing, in a
/// build without portal support.
#[cfg(not(feature = "portal"))]
pub(super) const fn system_appearance_at_launch() -> SystemAppearance {
    SystemAppearance::Unavailable(Unavailable::NotBuilt)
}

/// Nothing to follow in a build without portal support.
#[cfg(not(feature = "portal"))]
pub(super) const fn follow_system(_cx: &mut App) {}

/// Nothing to follow in the window: only macOS reads reduced motion again
/// as the window comes forward.
pub(super) const fn follow_window<V>(_window: &mut Window, _cx: &mut Context<V>)
where
    V: 'static,
{
}

/// Linux has no app to activate, only its window.
pub(super) const fn activate(_cx: &mut App) {}

/// Claims the app's socket before gpui connects to the display, so a
/// second copy opens nothing. `None` when a running copy took this launch.
pub(super) fn claim_instance() -> Option<Launches> {
    match single_instance::claim(&socket_path(var_os("XDG_RUNTIME_DIR"), &data_dir())) {
        Ok(Claim::Running) => {
            tracing::info!("loaf is already running; told it about this launch");
            None
        }
        Ok(Claim::First(instance)) => Some(Launches(Some(instance.listen_for_launches()))),
        Err(error) => {
            tracing::error!(%error, "couldn't claim the app's socket; running without single instance");
            Some(Launches(None))
        }
    }
}

/// Nothing to hook: later launches reach the socket.
pub(super) const fn refocus_on_reopen(_application: &Application) {}

/// Later launches of the app, as they reach the socket; none without it.
pub(super) struct Launches(Option<UnboundedReceiver<()>>);

impl Launches {
    /// Brings the window forward at each later launch.
    pub(super) fn on_run(self, cx: &mut App) {
        if let Some(mut launches) = self.0 {
            cx.spawn(async move |cx| {
                while launches.recv().await.is_some() {
                    cx.update(refocus);
                }
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn xdg_data_home_holds_the_data() {
        let dir = super::linux_data_dir(Some("/data".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/data/moe.loaf.chat"));
    }

    #[test]
    fn a_relative_xdg_data_home_is_ignored() {
        let dir = super::linux_data_dir(Some("data".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }

    #[test]
    fn without_xdg_data_home_the_data_is_in_local_share() {
        let dir = super::linux_data_dir(None, Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }

    #[test]
    fn the_socket_is_in_the_runtime_dir() {
        let path = super::socket_path(Some("/run/user/1000".into()), Path::new("/data"));
        assert_eq!(path, PathBuf::from("/run/user/1000/moe.loaf.chat.sock"));
    }

    #[test]
    fn without_an_absolute_runtime_dir_the_socket_is_in_the_data_folder() {
        for runtime_dir in [None, Some("run".into())] {
            let path = super::socket_path(runtime_dir, Path::new("/data"));
            assert_eq!(path, PathBuf::from("/data/instance.sock"));
        }
    }
}
