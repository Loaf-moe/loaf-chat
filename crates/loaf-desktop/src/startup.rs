//! Startup: logging, the core, the window.

use std::env::home_dir;
#[cfg(target_os = "linux")]
use std::env::var_os;
#[cfg(target_os = "linux")]
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::io;
use std::path::{Path, PathBuf};

#[cfg(all(target_os = "linux", feature = "portal"))]
use gpui::AsyncApp;
#[cfg(target_os = "linux")]
use gpui::WindowDecorations;
use gpui::{
    App, AppContext as _, Bounds, KeyBinding, TitlebarOptions, Window, WindowAppearance, WindowBounds, WindowOptions,
    px, size,
};
use gpui_base::{ReduceMotionPreference, set_reduce_motion_preference};
use loaf_core::core::{CoreConfig, StartError};
use loaf_core::settings::{AppSettings, Appearance, Motion};
#[cfg(target_os = "linux")]
use tokio::sync::mpsc::UnboundedReceiver;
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
use crate::identity::{APP_NAME, BUNDLE_ID};
use crate::messages;
#[cfg(all(target_os = "linux", feature = "portal"))]
use crate::platform::portal;
#[cfg(target_os = "linux")]
use crate::platform::system_settings::Unavailable;
use crate::platform::system_settings::{Scheme, SystemAppearance};
#[cfg(all(target_os = "linux", feature = "portal"))]
use crate::platform::system_settings::{read_cache, remove_cache, write_cache};
#[cfg(target_os = "linux")]
use crate::single_instance::{self, Claim};
use crate::ui::assets::Assets;
use crate::ui::fonts;
#[cfg(target_os = "macos")]
use crate::ui::motion;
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

/// Where the running copy listens for later launches: `$XDG_RUNTIME_DIR`,
/// or the data folder when that's unset or relative.
#[cfg(target_os = "linux")]
fn socket_path(runtime_dir: Option<OsString>, data_dir: &Path) -> PathBuf {
    runtime_dir
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map_or_else(
            || data_dir.join("instance.sock"),
            |dir| dir.join(format!("{BUNDLE_ID}.sock")),
        )
}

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
    // Before gpui connects to the display, so a second copy opens nothing.
    #[cfg(target_os = "linux")]
    let launches = match claim_instance() {
        Ok(Claim::Running) => {
            tracing::info!("loaf is already running; told it about this launch");
            return;
        }
        Ok(Claim::First(instance)) => Some(instance.listen_for_launches()),
        Err(error) => {
            tracing::error!(%error, "couldn't claim the app's socket; running without single instance");
            None
        }
    };
    let application = gpui_platform::application();
    // macOS hands a second launch to the running app.
    #[cfg(target_os = "macos")]
    application.on_reopen(refocus);
    // The logo's cat, and gpui-component's icons: the kit's, and the window controls' on Linux.
    let application = application.with_assets(Assets);
    application.run(move |cx: &mut App| {
        init(cx);
        #[cfg(target_os = "linux")]
        if let Some(launches) = launches {
            refocus_on_launch(launches, cx);
        }
        quit::install(cx, |cx| cx.quit());
        // Restore is offline and quick; the window opens on the right screen.
        let system = system_appearance_at_launch();
        cx.spawn(async move |cx| {
            let started = start().await;
            cx.update(|cx| {
                open_window(started, system, LOAF_MOE.to_owned(), cx);
                #[cfg(all(target_os = "linux", feature = "portal"))]
                follow_portal(system_cache(), cx);
            });
        })
        .detach();
    });
}

/// Claims the app's socket, or tells the running copy about this launch.
///
/// # Errors
///
/// No copy answered and the socket couldn't be bound.
#[cfg(target_os = "linux")]
fn claim_instance() -> io::Result<Claim> {
    single_instance::claim(&socket_path(var_os("XDG_RUNTIME_DIR"), &data_dir()))
}

/// Brings the window forward at each later launch.
#[cfg(target_os = "linux")]
fn refocus_on_launch(mut launches: UnboundedReceiver<()>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while launches.recv().await.is_some() {
            cx.update(refocus);
        }
    })
    .detach();
}

/// Brings the app and its window to the front, a minimised window included.
///
/// ponytail: on Wayland the compositor wants a token from a recent input to
/// raise a window, and gpui can't take the one the second launch was given,
/// so KDE's and GNOME's compositors mark the window as wanting attention
/// instead. Raising it needs gpui to accept an `XDG_ACTIVATION_TOKEN` from
/// outside.
pub fn refocus(cx: &mut App) {
    // Linux has no app to activate, only its window.
    #[cfg(target_os = "macos")]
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

/// The system's appearance as known when the window opens.
#[cfg(target_os = "macos")]
const fn system_appearance_at_launch() -> SystemAppearance {
    SystemAppearance::Window
}

/// The system's appearance as known when the window opens: nothing, in a
/// build without portal support.
#[cfg(all(target_os = "linux", not(feature = "portal")))]
const fn system_appearance_at_launch() -> SystemAppearance {
    SystemAppearance::Unavailable(Unavailable::NotBuilt)
}

/// The system's appearance as known when the window opens: the scheme the
/// desktop reported last launch, until it answers again.
#[cfg(all(target_os = "linux", feature = "portal"))]
fn system_appearance_at_launch() -> SystemAppearance {
    match read_cache(&system_cache()) {
        Ok(Some(scheme)) => SystemAppearance::Reported(scheme),
        Ok(None) => SystemAppearance::Asking,
        Err(error) => {
            tracing::warn!(%error, "couldn't read the cached system appearance");
            SystemAppearance::Asking
        }
    }
}

/// Where the desktop's last reported appearance is cached.
#[cfg(all(target_os = "linux", feature = "portal"))]
fn system_cache() -> PathBuf {
    linux_cache_dir(var_os("XDG_CACHE_HOME"), home_dir()).join("system.json")
}

/// `$XDG_CACHE_HOME/moe.loaf.chat`, or `~/.cache/moe.loaf.chat` when it's
/// unset or relative (the XDG spec says to ignore a relative one).
#[cfg(all(target_os = "linux", feature = "portal"))]
fn linux_cache_dir(xdg_cache_home: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    xdg_cache_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".cache")))
        .unwrap_or_default()
        .join(BUNDLE_ID)
}

/// Asks the settings portal for the desktop's light or dark, then follows
/// it, caching each answer at `cache`. Without an answer the system's
/// appearance is unavailable, and the cache goes.
#[cfg(all(target_os = "linux", feature = "portal"))]
fn follow_portal(cache: PathBuf, cx: &mut App) {
    use futures_util::StreamExt as _;

    let report = |scheme: Scheme, cache: &Path, cx: &mut AsyncApp| {
        cx.update(|cx| cx.set_global(SystemAppearance::Reported(scheme)));
        if let Err(error) = write_cache(cache, scheme) {
            tracing::warn!(%error, "couldn't cache the system appearance");
        }
    };
    cx.spawn(async move |cx| {
        let settings = match portal::connect().await {
            Ok((settings, scheme)) => {
                report(scheme, &cache, cx);
                settings
            }
            Err(error) => {
                tracing::info!(%error, "not following the desktop's settings");
                cx.update(|cx| cx.set_global(SystemAppearance::Unavailable(Unavailable::Portal(error))));
                if let Err(error) = remove_cache(&cache) {
                    tracing::warn!(%error, "couldn't remove the cached system appearance");
                }
                return;
            }
        };
        match settings.receive_color_scheme_changed().await {
            Ok(changes) => {
                let mut changes = Box::pin(changes);
                while let Some(scheme) = changes.next().await {
                    report(scheme.into(), &cache, cx);
                }
            }
            Err(error) => tracing::warn!(%error, "couldn't follow the desktop's light or dark"),
        }
    })
    .detach();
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
        titlebar: Some(titlebar()),
        // The Wayland app id and X11 class, which the desktop entry
        // `moe.loaf.chat.desktop` is named after.
        #[cfg(target_os = "linux")]
        app_id: Some(BUNDLE_ID.to_owned()),
        // What the compositor grants decides the chrome (`ui::window_chrome::WindowChrome`).
        #[cfg(target_os = "linux")]
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        apply_settings(window, cx);
        // The window lives as long as the app, and the observer with it.
        window.observe_window_appearance(apply_appearance).detach();
        let view = cx.new(|cx| {
            #[cfg(target_os = "macos")]
            motion::follow_reduced_motion(window, cx);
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
    #[cfg(target_os = "linux")]
    use std::path::{Path, PathBuf};

    use loaf_core::ports::secret_store::SecretStoreError;
    use tempfile::TempDir;
    use tracing::Level;

    use gpui::WindowAppearance;
    use gpui_base::ReduceMotionPreference;
    use loaf_core::settings::{Appearance, Motion};

    use super::{BridgeError, Failure, is_withheld, log_writer, worn_appearance, worn_motion};
    use crate::messages;
    use crate::platform::system_settings::{Scheme, SystemAppearance, Unavailable};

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

    #[cfg(target_os = "linux")]
    #[test]
    fn the_socket_is_in_the_runtime_dir() {
        let path = super::socket_path(Some("/run/user/1000".into()), Path::new("/data"));
        assert_eq!(path, PathBuf::from("/run/user/1000/moe.loaf.chat.sock"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn without_an_absolute_runtime_dir_the_socket_is_in_the_data_folder() {
        for runtime_dir in [None, Some("run".into())] {
            let path = super::socket_path(runtime_dir, Path::new("/data"));
            assert_eq!(path, PathBuf::from("/data/instance.sock"));
        }
    }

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

    #[cfg(all(target_os = "linux", feature = "portal"))]
    #[test]
    fn xdg_cache_home_holds_the_cache() {
        let dir = super::linux_cache_dir(Some("/cache".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/cache/moe.loaf.chat"));
    }

    #[cfg(all(target_os = "linux", feature = "portal"))]
    #[test]
    fn without_xdg_cache_home_the_cache_is_in_dot_cache() {
        for xdg in [None, Some("relative/cache".into())] {
            let dir = super::linux_cache_dir(xdg, Some("/home/me".into()));
            assert_eq!(dir, PathBuf::from("/home/me/.cache/moe.loaf.chat"));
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
