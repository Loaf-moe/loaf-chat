//! Startup: logging, the core, the window.

/// Startup on Linux.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use self::linux::{
    OS_NAME, activate, claim_instance, data_dir, follow_system, follow_window, refocus_on_reopen,
    system_appearance_at_launch, window_options,
};

/// Startup on macOS.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use self::macos::{
    OS_NAME, activate, claim_instance, data_dir, follow_system, follow_window, refocus_on_reopen,
    system_appearance_at_launch, window_options,
};

use std::path::Path;

use gpui::{App, AppContext as _, Bounds, KeyBinding, Window, WindowAppearance, WindowBounds, WindowOptions, px, size};
use gpui_base::{ReduceMotionPreference, set_reduce_motion_preference};
use loaf_core::core::{CoreConfig, StartError};
use loaf_core::settings::{AppSettings, Appearance, Motion};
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
use crate::features::settings::{OpenSettings, SETTINGS_KEYSTROKE, default_appearance};
use crate::features::sign_in::LOAF_MOE;
use crate::frames;
use crate::identity::APP_NAME;
use crate::messages;
use crate::platform::system_settings::{Scheme, SystemAppearance};
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme::Theme;
use crate::{platform, quit};

/// Opens the platform ports and starts the core on them.
///
/// # Errors
///
/// What stopped it, worded for the window.
pub async fn start() -> Result<Bridge, Failure> {
    let data_dir = data_dir();
    let (platform, frames, picks) = platform::ports(&data_dir).map_err(BridgeError::from)?;
    let config = CoreConfig {
        data_dir,
        device_name: format!("{APP_NAME} on {OS_NAME}"),
        platform,
    };
    Ok(Bridge::start(config, frames, picks).await?)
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
            BridgeError::Core(StartError::Runtime(_)) | BridgeError::WebClient(_) => Self {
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
    let Some(launches) = claim_instance() else {
        return;
    };
    let application = gpui_platform::application();
    refocus_on_reopen(&application);
    // The logo's cat, and gpui-component's icons: the kit's, and the window controls' on Linux.
    let application = application.with_assets(Assets);
    application.run(move |cx: &mut App| {
        frames::record(cx);
        init(cx);
        launches.on_run(cx);
        quit::install(cx, |cx| cx.quit());
        // Restore is offline and quick; the window opens on the right screen.
        let system = system_appearance_at_launch();
        cx.spawn(async move |cx| {
            let started = start().await;
            cx.update(|cx| {
                open_window(started, system, LOAF_MOE.to_owned(), cx);
                follow_system(cx);
            });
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
    activate(cx);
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
    cx.bind_keys([KeyBinding::new(SETTINGS_KEYSTROKE, OpenSettings, None)]);
    Theme::register(cx);
    if let Err(error) = fonts::register(cx) {
        tracing::error!(%error, "fonts");
    }
}

/// Opens the app's one window, on how startup went and what the system
/// reports of its settings. Signing in starts by discovering `home`.
pub fn open_window(started: Result<Bridge, Failure>, system: SystemAppearance, home: String, cx: &mut App) {
    cx.set_global(system);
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
        apply_settings(window, cx);
        // The window lives as long as the app, and the observer with it.
        window.observe_window_appearance(apply_appearance).detach();
        let view = cx.new(|cx| {
            follow_window(window, cx);
            Root::new(started, window, cx)
        });
        let root = view.downgrade();
        let handle = window.window_handle();
        // Runs inside the window's own dispatch, so it opens the page after.
        cx.on_action(move |_: &OpenSettings, cx| {
            let root = root.clone();
            cx.defer(move |cx| {
                drop(handle.update(cx, |_, window, cx| {
                    drop(root.update(cx, |root, cx| root.open_settings(window, cx)));
                }));
            });
        });
        cx.new(|cx| gpui_component::Root::new(view, window, cx))
    });
    if let Err(error) = opened {
        tracing::error!(%error, "couldn't open the window");
    }
}

/// Sets Loaf's tokens, and Loaf's theme registered with gpui-component, for
/// the appearance the settings pick, the window's for `System`.
pub fn apply_appearance(window: &mut Window, cx: &mut App) {
    let picked = picked_settings(cx).appearance;
    let worn = worn_appearance(picked, cx.global::<SystemAppearance>(), window.appearance());
    Theme::apply(worn, cx);
}

/// Wears the picked appearance and motion, or the platform's defaults.
pub fn apply_settings(window: &mut Window, cx: &mut App) {
    apply_appearance(window, cx);
    let worn = worn_motion(picked_settings(cx).motion, cx.global::<SystemAppearance>());
    set_reduce_motion_preference(worn, cx);
}

/// The settings picked; none before the core has started.
fn picked_settings(cx: &App) -> AppSettings {
    cx.try_global::<Bridge>()
        .map_or_else(AppSettings::default, |bridge| bridge.core().settings().get())
}

/// Who decides whether transitions move, for `picked` and the system
/// reporting `system`: the system's own reading where it reports one, the
/// app everywhere else.
#[must_use]
pub const fn worn_motion(picked: Option<Motion>, system: &SystemAppearance) -> ReduceMotionPreference {
    match picked {
        Some(Motion::Reduced) => ReduceMotionPreference::Reduce,
        Some(Motion::System) | None if system.reports() => ReduceMotionPreference::System,
        Some(Motion::Full | Motion::System) | None => ReduceMotionPreference::Allow,
    }
}

/// What the window wears for `picked`, the system reporting `system` and the
/// window's own being `window`. The system's, unreported, is light.
#[must_use]
pub const fn worn_appearance(
    picked: Option<Appearance>,
    system: &SystemAppearance,
    window: WindowAppearance,
) -> WindowAppearance {
    let picked = match picked {
        Some(picked) => picked,
        None => default_appearance(system),
    };
    match (picked, system) {
        (Appearance::Light, _)
        | (
            Appearance::System,
            SystemAppearance::Reported(Scheme::Light) | SystemAppearance::Asking | SystemAppearance::Unavailable(_),
        ) => WindowAppearance::Light,
        (Appearance::Dark, _) | (Appearance::System, SystemAppearance::Reported(Scheme::Dark)) => {
            WindowAppearance::Dark
        }
        (Appearance::System, SystemAppearance::Window) => window,
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs::write;

    use loaf_core::ports::secret_store::SecretStoreError;
    use tempfile::TempDir;
    use tracing::Level;

    use gpui::WindowAppearance;
    use gpui_base::ReduceMotionPreference;
    use loaf_core::settings::{Appearance, Motion};

    use super::{BridgeError, Failure, is_withheld, log_writer, worn_appearance, worn_motion};
    use crate::messages;
    use crate::platform::system_settings::{Scheme, SystemAppearance, Unavailable};

    /// Every state of the system's appearance.
    fn systems() -> [SystemAppearance; 5] {
        [
            SystemAppearance::Window,
            SystemAppearance::Reported(Scheme::Light),
            SystemAppearance::Reported(Scheme::Dark),
            SystemAppearance::Asking,
            SystemAppearance::Unavailable(Unavailable::NotBuilt),
        ]
    }

    #[test]
    fn a_picked_full_or_reduced_motion_is_worn_whatever_the_system() {
        for system in systems() {
            assert_eq!(worn_motion(Some(Motion::Full), &system), ReduceMotionPreference::Allow);
            assert_eq!(
                worn_motion(Some(Motion::Reduced), &system),
                ReduceMotionPreference::Reduce
            );
        }
    }

    #[test]
    fn the_systems_motion_is_followed_where_it_reports() {
        for system in [SystemAppearance::Window, SystemAppearance::Reported(Scheme::Light)] {
            for picked in [Some(Motion::System), None] {
                assert_eq!(
                    worn_motion(picked, &system),
                    ReduceMotionPreference::System,
                    "{system:?}"
                );
            }
        }
    }

    #[test]
    fn where_the_system_doesnt_report_the_app_takes_motion_over_as_full() {
        for system in [
            SystemAppearance::Asking,
            SystemAppearance::Unavailable(Unavailable::NotBuilt),
        ] {
            for picked in [Some(Motion::System), None] {
                assert_eq!(
                    worn_motion(picked, &system),
                    ReduceMotionPreference::Allow,
                    "{system:?}"
                );
            }
        }
    }

    #[test]
    fn a_picked_light_or_dark_is_worn_whatever_the_system() {
        for system in systems() {
            for window in [WindowAppearance::Light, WindowAppearance::Dark] {
                let worn = |picked| worn_appearance(Some(picked), &system, window);
                assert_eq!(worn(Appearance::Light), WindowAppearance::Light);
                assert_eq!(worn(Appearance::Dark), WindowAppearance::Dark);
            }
        }
    }

    #[test]
    fn the_system_picked_or_by_default_wears_what_it_reports() {
        let cases = [
            (SystemAppearance::Window, WindowAppearance::VibrantDark),
            (SystemAppearance::Reported(Scheme::Dark), WindowAppearance::Dark),
            (SystemAppearance::Reported(Scheme::Light), WindowAppearance::Light),
        ];
        for (system, worn) in cases {
            for picked in [Some(Appearance::System), None] {
                assert_eq!(
                    worn_appearance(picked, &system, WindowAppearance::VibrantDark),
                    worn,
                    "{system:?}"
                );
            }
        }
    }

    #[test]
    fn a_reported_scheme_is_worn_whatever_the_window_says() {
        let worn = worn_appearance(
            Some(Appearance::System),
            &SystemAppearance::Reported(Scheme::Dark),
            WindowAppearance::Light,
        );
        assert_eq!(worn, WindowAppearance::Dark);
    }

    #[test]
    fn the_system_unknown_or_unavailable_is_light() {
        for system in [
            SystemAppearance::Asking,
            SystemAppearance::Unavailable(Unavailable::NotBuilt),
        ] {
            for picked in [Some(Appearance::System), None] {
                assert_eq!(
                    worn_appearance(picked, &system, WindowAppearance::Dark),
                    WindowAppearance::Light,
                    "{system:?}"
                );
            }
        }
    }

    #[test]
    fn a_store_that_wont_open_names_the_store_and_why() {
        let error = SecretStoreError::NotRunning;

        let failure = Failure::from(BridgeError::SecretStore(error.clone()));

        assert_eq!(failure.heading, messages::COULDNT_OPEN_SECRET_STORE);
        assert_eq!(failure.detail, messages::secret_store_cause(&error));
    }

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
