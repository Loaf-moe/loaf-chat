//! Startup: logging, the core, the window.

use std::env::home_dir;
#[cfg(target_os = "linux")]
use std::env::var_os;
#[cfg(target_os = "linux")]
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, Bounds, TitlebarOptions, Window, WindowBounds, WindowOptions, px, size};
use loaf_core::core::{CoreConfig, StartError};
use tracing_appender::non_blocking::NonBlocking;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;

use crate::app::Root;
use crate::bridge::{Bridge, BridgeError};
use crate::identity::{APP_NAME, BUNDLE_ID};
use crate::ui::fonts;
use crate::ui::theme::Theme;
use crate::{platform, quit};

/// The OS in the name the session's device gets on the homeserver.
#[cfg(target_os = "macos")]
const OS_NAME: &str = "macOS";
/// The OS in the name the session's device gets on the homeserver.
#[cfg(target_os = "linux")]
const OS_NAME: &str = "Linux";

/// Where the app keeps the Matrix store and its logs.
#[cfg(target_os = "macos")]
fn data_dir() -> PathBuf {
    home_dir()
        .unwrap_or_default()
        .join("Library/Application Support")
        .join(BUNDLE_ID)
}

/// Where the app keeps the Matrix store and its logs.
#[cfg(target_os = "linux")]
fn data_dir() -> PathBuf {
    linux_data_dir(var_os("XDG_DATA_HOME"), home_dir())
}

/// `$XDG_DATA_HOME/moe.loaf.chat`, or `~/.local/share/moe.loaf.chat` when
/// it's unset or relative (the XDG spec says to ignore a relative one).
#[cfg(target_os = "linux")]
fn linux_data_dir(xdg_data_home: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    xdg_data_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))
        .unwrap_or_default()
        .join(BUNDLE_ID)
}

/// Opens the platform ports and starts the core on them.
///
/// # Errors
///
/// What stopped it, worded for the window.
pub async fn start() -> Result<Bridge, Failure> {
    let config = CoreConfig {
        data_dir: data_dir(),
        device_name: format!("{APP_NAME} on {OS_NAME}"),
        platform: platform::ports().map_err(BridgeError::from)?,
    };
    Ok(Bridge::start(config).await?)
}

/// Why the app couldn't start, as the window says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What failed, naming the folder when it was the data folder.
    pub heading: String,
    /// The platform's reason.
    pub detail: String,
}

impl From<BridgeError> for Failure {
    fn from(error: BridgeError) -> Self {
        tracing::error!(%error, "the app couldn't start");
        let heading = match &error {
            BridgeError::Core(StartError::DataDir(_)) => {
                format!("couldn't create the data folder at {}", data_dir().display())
            }
            BridgeError::Keychain(_) => "couldn't open your keychain".to_owned(),
            BridgeError::Core(StartError::Runtime(_)) => "loaf couldn't start".to_owned(),
        };
        Self {
            heading,
            detail: error.to_string(),
        }
    }
}

/// A writer to `dir`, a file a day, or `None` if the folder can't be made:
/// the start-failure face reports that, so logging stays quiet.
fn log_writer(dir: &Path) -> Option<(NonBlocking, WorkerGuard)> {
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("loaf.log")
        .build(dir)
        .ok()
        .map(tracing_appender::non_blocking)
}

/// Logs to `data_dir/logs` when it can. The guard flushes on drop.
fn start_logging() -> Option<WorkerGuard> {
    let (writer, guard) = log_writer(&data_dir().join("logs"))?;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(writer)
        .with_ansi(false)
        .init();
    Some(guard)
}

/// Starts the core, then runs the app until its window closes.
pub fn run() {
    let _logs = start_logging();
    let application = gpui_platform::application();
    // macOS hands a second launch to the running app.
    #[cfg(target_os = "macos")]
    application.on_reopen(refocus);
    application.run(move |cx: &mut App| {
        gpui_component::init(cx);
        quit::install(cx, |cx| cx.quit());
        if let Err(error) = fonts::register(cx) {
            tracing::error!(%error, "fonts");
        }
        // Restore is offline and quick; the window opens on the right screen.
        cx.spawn(async move |cx| {
            let started = start().await;
            cx.update(|cx| open_window(started, cx));
        })
        .detach();
    });
}

/// Brings the app and its window to the front, a minimised window included.
#[cfg(target_os = "macos")]
fn refocus(cx: &mut App) {
    cx.activate(true);
    if let Some(window) = cx.windows().first()
        && let Err(error) = window.update(cx, |_, window, _| window.activate_window())
    {
        tracing::error!(%error, "couldn't bring the window forward");
    }
}

/// The title bar: the window's name, nothing drawn, and the traffic lights
/// over the page.
#[cfg(target_os = "macos")]
fn titlebar() -> TitlebarOptions {
    TitlebarOptions {
        title: Some(APP_NAME.into()),
        appears_transparent: true,
        traffic_light_position: Some(gpui::point(px(16.0), px(16.0))),
    }
}

/// The title bar: the window's name.
#[cfg(target_os = "linux")]
fn titlebar() -> TitlebarOptions {
    TitlebarOptions {
        title: Some(APP_NAME.into()),
        ..TitlebarOptions::default()
    }
}

/// Opens the app's one window, on how startup went.
fn open_window(started: Result<Bridge, Failure>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(960.0), px(620.0)),
            cx,
        ))),
        window_min_size: Some(size(px(760.0), px(520.0))),
        titlebar: Some(titlebar()),
        ..WindowOptions::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        apply_appearance(window, cx);
        // The window lives as long as the app, and the observer with it.
        window.observe_window_appearance(apply_appearance).detach();
        let view = cx.new(|cx| Root::new(started, window, cx));
        cx.new(|cx| gpui_component::Root::new(view, window, cx))
    });
    if let Err(error) = opened {
        tracing::error!(%error, "couldn't open the window");
    }
}

/// Sets loaf's tokens and gpui-component's own theme for the window's
/// appearance, so both follow the system's light and dark.
fn apply_appearance(window: &mut Window, cx: &mut App) {
    cx.set_global(Theme::for_appearance(window.appearance()));
    gpui_component::Theme::sync_system_appearance(Some(window), cx);
    window.refresh();
}

#[cfg(test)]
mod tests {
    use std::fs::write;
    #[cfg(target_os = "linux")]
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::log_writer;
    #[cfg(target_os = "macos")]
    use crate::test_support::themed_window;

    /// A view that draws nothing.
    #[cfg(target_os = "macos")]
    struct Empty;

    #[cfg(target_os = "macos")]
    impl gpui::Render for Empty {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xdg_data_home_holds_the_data() {
        let dir = super::linux_data_dir(Some("/data".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/data/moe.loaf.chat"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_relative_xdg_data_home_is_ignored() {
        let dir = super::linux_data_dir(Some("data".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn without_xdg_data_home_the_data_is_in_local_share() {
        let dir = super::linux_data_dir(None, Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn reopening_brings_the_window_forward(cx: &mut gpui::TestAppContext) {
        let (_, cx) = themed_window(cx, gpui::WindowAppearance::Light, |_, _| Empty);
        cx.deactivate_window();
        // Outside the window's own update, as the platform calls it.
        cx.update(|_, cx| cx.defer(super::refocus));
        cx.run_until_parked();
        assert!(cx.update(|window, _| window.is_window_active()));
    }

    #[test]
    fn unwritable_log_folder_gives_no_writer() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("not-a-folder");
        write(&file, "x").unwrap();
        assert!(log_writer(&file.join("logs")).is_none());
    }

    #[test]
    fn writable_log_folder_gives_a_writer() {
        let dir = TempDir::new().unwrap();
        assert!(log_writer(&dir.path().join("logs")).is_some());
    }
}
