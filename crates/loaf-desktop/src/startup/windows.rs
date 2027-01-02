//! Startup on Windows: the data folder, the window's options, the TLS
//! backend, and the named pipe that keeps the app to one running copy.

use std::env::{home_dir, var_os};
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use gpui::{App, Application, TitlebarOptions, WindowOptions};
use rustls::crypto::aws_lc_rs;

use super::launches::Launches;
pub(super) use super::launches::refocus_on_launch;
use crate::identity::{APP_NAME, BUNDLE_ID};
use crate::single_instance::{self, Claim};

/// The OS in the name the session's device gets on the homeserver.
pub(super) const OS_NAME: &str = "Windows";

/// Where the app keeps the Matrix store and its logs.
pub(super) fn data_dir() -> PathBuf {
    windows_data_dir(var_os("APPDATA"), home_dir())
}

/// `%APPDATA%\moe.loaf.chat`, or `AppData\Roaming\moe.loaf.chat` under the
/// home folder when `APPDATA` is unset.
fn windows_data_dir(appdata: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    appdata
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join("AppData").join("Roaming")))
        .unwrap_or_default()
        .join(BUNDLE_ID)
}

/// Makes AWS-LC the TLS backend of every rustls connection that names none.
/// The build holds two backends (AWS-LC and ring), and rustls panics when
/// asked to pick between them.
pub(super) fn choose_tls_backend() {
    // Fails when a backend is chosen already, which then stays.
    drop(aws_lc_rs::default_provider().install_default());
}

/// This run's later launches, or `None` when a copy is already running and
/// was told about this launch.
pub(super) fn claim_launches() -> Option<Launches> {
    Launches::from_claim(claim_instance())
}

/// Claims the app's named pipe, or tells the running copy about this launch.
///
/// # Errors
///
/// No copy answered and the pipe couldn't be created.
fn claim_instance() -> io::Result<Claim> {
    single_instance::claim(&single_instance::pipe_name(var_os("USERNAME")))
}

/// Nothing before the app runs: [`refocus_on_launch`] hears of each launch.
pub(super) const fn refocus_on_reopen(_application: &Application) {}

/// Nothing: Windows has no app to activate, only its window.
pub(super) const fn activate_app(_cx: &App) {}

/// The window's options: the title bar has the window's name, nothing
/// drawn; Loaf draws the bar and its window buttons
/// (`ui::window_chrome::WindowChrome`).
pub(super) fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            appears_transparent: true,
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    }
}

#[cfg(test)]
mod unit_tests {
    use std::path::Path;

    use rustls::crypto::CryptoProvider;

    use super::{choose_tls_backend, windows_data_dir};

    #[test]
    fn startup_names_the_tls_backend() {
        choose_tls_backend();
        assert!(CryptoProvider::get_default().is_some());
    }

    #[test]
    fn appdata_holds_the_data() {
        let dir = windows_data_dir(Some("roaming".into()), Some("home".into()));
        assert_eq!(dir, Path::new("roaming").join("moe.loaf.chat"));
    }

    #[test]
    fn without_appdata_the_data_is_in_the_homes_roaming_folder() {
        let dir = windows_data_dir(None, Some("home".into()));
        assert_eq!(
            dir,
            Path::new("home").join("AppData").join("Roaming").join("moe.loaf.chat")
        );
    }
}
