//! Startup: logging, the core, the window.

use std::env::home_dir;
use std::path::PathBuf;

use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use loaf_core::core::CoreConfig;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::daily;
use tracing_subscriber::EnvFilter;

use crate::app::Root;
use crate::bridge::Bridge;
use crate::platform;
use crate::ui::fonts;
use crate::ui::theme::Theme;

/// Where the app keeps the Matrix store and its logs.
fn data_dir() -> PathBuf {
    home_dir()
        .unwrap_or_default()
        .join("Library/Application Support/moe.loaf.chat")
}

/// What the core is started with.
pub fn config() -> CoreConfig {
    CoreConfig {
        data_dir: data_dir(),
        device_name: "Loaf Chat on macOS".to_owned(),
        platform: platform::ports(),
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
    let started = Bridge::start(config());
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        if let Err(error) = fonts::register(cx) {
            tracing::error!(%error, "fonts");
        }
        let root = match started {
            Ok(bridge) => {
                cx.set_global(bridge);
                Root::Started
            }
            Err(error) => {
                tracing::error!(%error, "core didn't start");
                Root::Failed {
                    data_dir: data_dir(),
                    message: error.to_string(),
                }
            }
        };
        open_window(root, cx);
    });
}

/// Opens the app's one window on `root`.
fn open_window(root: Root, cx: &mut App) {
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
        cx.set_global(Theme::for_appearance(window.appearance()));
        let view = cx.new(|_| root);
        cx.new(|cx| gpui_component::Root::new(view, window, cx))
    });
    if let Err(error) = opened {
        tracing::error!(%error, "couldn't open the window");
    }
}
