//! Startup on Linux: the XDG data folder, the window's options, and the
//! socket that keeps the app to one running copy.

use core::time::Duration;
use std::env::{home_dir, var_os};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use gpui::{App, Application, TitlebarOptions, WindowDecorations, WindowOptions};

use super::launches::Launches;
pub(super) use super::launches::refocus_on_launch;
use crate::identity::{APP_NAME, BUNDLE_ID};
use crate::single_instance::{self, Claim};
use crate::updates;

/// The OS in the name the session's device gets on the homeserver.
pub(super) const OS_NAME: &str = "Linux";

/// How long the app the Flatpak portal starts after an update waits for the
/// copy it replaces to quit.
const RELAUNCH_PATIENCE: Duration = Duration::from_secs(10);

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
/// or the data folder when that's unset or relative. Each run of a Flatpak
/// has a runtime folder of its own, and the runs of one app share the
/// folder `app/<its id>` inside it.
fn socket_path(runtime_dir: Option<OsString>, flatpak_id: Option<OsString>, data_dir: &Path) -> PathBuf {
    runtime_dir
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map_or_else(
            || data_dir.join("instance.sock"),
            |dir| {
                flatpak_id
                    .map_or(dir.clone(), |id| dir.join("app").join(id))
                    .join(format!("{BUNDLE_ID}.sock"))
            },
        )
}

/// This run's later launches, or `None` when a copy is already running and
/// was told about this launch.
pub(super) fn claim_launches() -> Option<Launches> {
    Launches::from_claim(claim_instance())
}

/// Nothing: the calls engine names the TLS backend of its connections.
pub(super) const fn choose_tls_backend() {}

/// Claims the app's socket, or tells the running copy about this launch.
///
/// # Errors
///
/// No copy answered and the socket couldn't be bound.
fn claim_instance() -> io::Result<Claim> {
    let path = socket_path(var_os("XDG_RUNTIME_DIR"), var_os("FLATPAK_ID"), &data_dir());
    if var_os(updates::flatpak::RELAUNCHED).is_some() {
        single_instance::claim_once_free(&path, RELAUNCH_PATIENCE)
    } else {
        single_instance::claim(&path)
    }
}

/// Nothing before the app runs: [`refocus_on_launch`] hears of each launch.
pub(super) const fn refocus_on_reopen(_application: &Application) {}

/// Nothing: Linux has no app to activate, only its window.
pub(super) const fn activate_app(_cx: &App) {}

/// The window's options: the title bar has the window's name, and the
/// window its app id and decorations.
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

#[cfg(test)]
mod unit_tests {
    use std::path::{Path, PathBuf};

    use super::{linux_data_dir, socket_path};

    #[test]
    fn xdg_data_home_holds_the_data() {
        let dir = linux_data_dir(Some("/data".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/data/moe.loaf.chat"));
    }

    #[test]
    fn a_relative_xdg_data_home_is_ignored() {
        let dir = linux_data_dir(Some("data".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }

    #[test]
    fn without_xdg_data_home_the_data_is_in_local_share() {
        let dir = linux_data_dir(None, Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }

    #[test]
    fn the_socket_is_in_the_runtime_dir() {
        let path = socket_path(Some("/run/user/1000".into()), None, Path::new("/data"));
        assert_eq!(path, PathBuf::from("/run/user/1000/moe.loaf.chat.sock"));
    }

    #[test]
    fn a_flatpaks_socket_is_in_the_folder_its_instances_share() {
        let path = socket_path(
            Some("/run/user/1000".into()),
            Some("moe.loaf.chat".into()),
            Path::new("/data"),
        );
        assert_eq!(
            path,
            PathBuf::from("/run/user/1000/app/moe.loaf.chat/moe.loaf.chat.sock")
        );
    }

    #[test]
    fn without_an_absolute_runtime_dir_the_socket_is_in_the_data_folder() {
        for runtime_dir in [None, Some("run".into())] {
            let path = socket_path(runtime_dir, None, Path::new("/data"));
            assert_eq!(path, PathBuf::from("/data/instance.sock"));
        }
    }
}
