//! Startup: logging, the core, the window.

use std::env::home_dir;
use std::path::PathBuf;

use gpui::{App, AppContext as _, Bounds, TitlebarOptions, Window, WindowBounds, WindowOptions, px, size};
use loaf_core::core::{CoreConfig, StartError};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::daily;
use tracing_subscriber::EnvFilter;

use crate::app::Root;
use crate::bridge::{Bridge, BridgeError};
use crate::platform;
use crate::ui::fonts;
use crate::ui::theme::Theme;

/// Where the app keeps the Matrix store and its logs.
fn data_dir() -> PathBuf {
    home_dir()
        .unwrap_or_default()
        .join("Library/Application Support/moe.loaf.chat")
}

/// Opens the platform ports and starts the core on them.
///
/// # Errors
///
/// What stopped it, worded for the window.
pub fn start() -> Result<Bridge, Failure> {
    let config = CoreConfig {
        data_dir: data_dir(),
        device_name: "Loaf Chat on macOS".to_owned(),
        platform: platform::ports().map_err(BridgeError::from)?,
    };
    Ok(Bridge::start(config)?)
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
            BridgeError::Runtime(_) => "loaf couldn't start".to_owned(),
        };
        Self {
            heading,
            detail: error.to_string(),
        }
    }
}

/// Logs to `data_dir/logs`, a file a day. The guard flushes on drop.
fn start_logging() -> WorkerGuard {
    let (writer, guard) = tracing_appender::non_blocking(daily(data_dir().join("logs"), "loaf.log"));
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(writer)
        .with_ansi(false)
        .init();
    guard
}

/// Starts the core, then runs the app until its window closes.
pub fn run() {
    let _logs = start_logging();
    let started = start();
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        if let Err(error) = fonts::register(cx) {
            tracing::error!(%error, "fonts");
        }
        open_window(started, cx);
    });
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
        titlebar: Some(TitlebarOptions {
            title: Some("Loaf Chat".into()),
            ..TitlebarOptions::default()
        }),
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
