//! Startup: logging, the core, the window.

/// Startup on macOS.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::{
    OS_NAME, activate_app, choose_tls_backend, claim_launches, data_dir, refocus_on_launch, refocus_on_reopen,
    window_options,
};

/// Startup on Linux.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::{
    OS_NAME, activate_app, choose_tls_backend, claim_launches, data_dir, refocus_on_launch, refocus_on_reopen,
    window_options,
};

/// Startup on Windows.
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows::{
    OS_NAME, activate_app, choose_tls_backend, claim_launches, data_dir, refocus_on_launch, refocus_on_reopen,
    window_options,
};

/// Later launches where the running copy listens for them itself.
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod launches;

use std::path::Path;

use gpui::{App, AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
use loaf_core::core::{CoreConfig, StartError};
use tracing::Level;
use tracing_appender::non_blocking::NonBlocking;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, fmt};

use crate::app::{Home, Root};
use crate::bridge::{Bridge, BridgeError};
use crate::features::settings;
use crate::features::sign_in::LOAF_MOE;
use crate::identity::APP_NAME;
use crate::messages;
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme::Theme;
use crate::{platform, quit, updates};

/// Opens the platform ports and starts the core on them.
///
/// # Errors
///
/// What stopped it, worded for the window.
pub async fn start() -> Result<Bridge, Failure> {
    let data_dir = data_dir();
    let (platform, frames) = platform::ports(&data_dir).map_err(BridgeError::from)?;
    let config = CoreConfig {
        data_dir,
        device_name: format!("{APP_NAME} on {OS_NAME}"),
        platform,
    };
    Ok(Bridge::start(config, frames).await?)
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
        match &error {
            BridgeError::Core(StartError::DataDir(_)) => Self {
                heading: messages::couldnt_create_data_folder(&data_dir()),
                detail: error.to_string(),
            },
            BridgeError::SecretStore(store) => Self {
                heading: messages::COULDNT_OPEN_SECRET_STORE.to_owned(),
                detail: messages::secret_store_cause(store),
            },
            BridgeError::Core(StartError::Runtime(_)) => Self {
                heading: messages::LOAF_COULDNT_START.to_owned(),
                detail: error.to_string(),
            },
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

/// Whether a line of `target` at `level` stays out of the log whatever
/// `RUST_LOG` asks for:
///
/// - `LiveKit`'s engine at every level: its lines hold the call token, TURN
///   credentials and ICE passwords;
/// - `LiveKit`'s room below info: at debug it logs the sync state it sends
///   when a call is resumed, with the ICE passwords in it;
/// - a websocket's handshake below info: at trace it is the whole request,
///   with the call token in it;
/// - `WebRTC` below error: it warns about every frame whose key doesn't
///   fit, and its debug lines can hold media keys.
fn is_withheld(target: &str, level: Level) -> bool {
    target.starts_with("livekit::rtc_engine")
        || (target.starts_with("livekit::room") && level > Level::INFO)
        || (target.starts_with("tungstenite") && level > Level::INFO)
        || (target.starts_with("libwebrtc") && level > Level::ERROR)
}

/// Logs to `data_dir/logs` when it can: what `RUST_LOG` asks for, info
/// without it, less what [`is_withheld`]. The guard flushes on drop.
fn start_logging() -> Option<WorkerGuard> {
    let (writer, guard) = log_writer(&data_dir().join("logs"))?;
    let asked = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(filter_fn(|line| !is_withheld(line.target(), *line.level())))
        .with(asked)
        .with(fmt::layer().with_writer(writer).with_ansi(false))
        .init();
    Some(guard)
}

/// Starts the core, then runs the app until its window closes.
pub fn run() {
    let _logs = start_logging();
    choose_tls_backend();
    // Before gpui connects to the display, so a second copy opens nothing.
    let Some(launches) = claim_launches() else {
        return;
    };
    let application = gpui_platform::application();
    refocus_on_reopen(&application);
    // The logo's cat, and gpui-component's icons: the kit's, and the window controls' on Linux.
    let application = application.with_assets(Assets);
    application.run(move |cx: &mut App| {
        init(cx);
        refocus_on_launch(launches, cx);
        quit::install(cx, |cx| cx.quit());
        updates::start(cx);
        // Restore is offline and quick; the window opens on the right screen.
        cx.spawn(async move |cx| {
            let started = start().await;
            cx.update(|cx| open_window(started, LOAF_MOE.to_owned(), cx));
        })
        .detach();
    });
}

/// Brings the app and its window to the front, a minimised window included.
///
/// ponytail: on Wayland the compositor wants a token from a recent input to
/// raise a window, and gpui can't take the one the second launch was given,
/// so KDE's and GNOME's compositors mark the window as wanting attention
/// instead. Raising it needs gpui to accept an `XDG_ACTIVATION_TOKEN` from
/// outside.
pub fn refocus(cx: &mut App) {
    activate_app(cx);
    if let Some(window) = cx.windows().first()
        && let Err(error) = window.update(cx, |_, window, _| window.activate_window())
    {
        tracing::error!(%error, "couldn't bring the window forward");
    }
}

/// Readies gpui-component, Loaf's theme in it, and Loaf's fonts; the app
/// does this before its window opens.
pub fn init(cx: &mut App) {
    gpui_component::init(cx);
    Theme::register(cx);
    settings::bind_shortcut(cx);
    if let Err(error) = fonts::register(cx) {
        tracing::error!(%error, "fonts");
    }
}

/// Opens the app's one window, on how startup went. Signing in starts by
/// discovering `home`.
pub fn open_window(started: Result<Bridge, Failure>, home: String, cx: &mut App) {
    cx.set_global(Home(home));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(960.0), px(620.0)),
            cx,
        ))),
        window_min_size: Some(size(px(760.0), px(520.0))),
        ..window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| {
            // The system's light or dark changes with the window's
            // appearance. Its reduced motion is changed in the system's
            // settings, which takes the window's focus away. The window
            // lives as long as the app, and the observers with it.
            cx.observe_window_appearance(window, Root::wear_settings).detach();
            cx.observe_window_activation(window, |root, window, cx| {
                if window.is_window_active() {
                    root.wear_settings(window, cx);
                }
            })
            .detach();
            Root::new(started, window, cx)
        });
        cx.new(|cx| gpui_component::Root::new(view, window, cx))
    });
    if let Err(error) = opened {
        tracing::error!(%error, "couldn't open the window");
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs::write;

    use tempfile::TempDir;
    use tracing::Level;

    use super::{is_withheld, log_writer};

    #[test]
    fn the_calls_engine_is_never_logged() {
        // Its lines hold the call token, TURN credentials and ICE passwords.
        for level in [Level::ERROR, Level::INFO, Level::TRACE] {
            assert!(is_withheld("livekit::rtc_engine", level));
            assert!(is_withheld("livekit::rtc_engine::rtc_session", level));
        }
        assert!(!is_withheld("livekit_signaling::signal_stream", Level::INFO));
    }

    #[test]
    fn a_calls_room_is_logged_without_its_sync_state() {
        // The sync state, with the ICE passwords in it, is logged at debug.
        for level in [Level::DEBUG, Level::TRACE] {
            assert!(is_withheld("livekit::room", level));
        }
        for level in [Level::INFO, Level::ERROR] {
            assert!(!is_withheld("livekit::room", level));
        }
    }

    #[test]
    fn a_websocket_handshake_is_logged_without_its_request() {
        // The request, with the call token in it, is logged at trace.
        assert!(is_withheld("tungstenite::handshake::client", Level::TRACE));
        assert!(is_withheld("tungstenite::handshake::client", Level::DEBUG));
        assert!(!is_withheld("tungstenite::handshake::client", Level::WARN));
    }

    #[test]
    fn webrtc_logs_its_errors_alone() {
        assert!(is_withheld("libwebrtc", Level::WARN));
        assert!(is_withheld("libwebrtc", Level::DEBUG));
        assert!(!is_withheld("libwebrtc", Level::ERROR));
    }

    #[test]
    fn the_apps_own_lines_are_logged_at_any_level() {
        assert!(!is_withheld("loaf_core::calls::connections", Level::TRACE));
        assert!(!is_withheld("matrix_sdk::http_client", Level::DEBUG));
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
