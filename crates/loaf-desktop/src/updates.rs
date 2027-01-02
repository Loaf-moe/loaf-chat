//! Updates: which release this build is, and how a build like it gets onto
//! a newer one.

// The engine installs an AppImage only on Linux.
#[cfg(all(test, target_os = "linux"))]
mod feed_tests;
pub mod flatpak;
pub mod notice;

use core::str::FromStr;
use core::time::Duration;
use std::env;
use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, Entity, Global};
use gpui_updater::{AppcastSource, EngineConfig, UpdateStatus, Updater, Verification};
use semver::Version;

/// The feed every release is listed in.
pub const FEED_URL: &str = "https://get.loaf.moe/appcast.xml";
/// The public half of the key every release is signed with.
pub const SPARKLE_PUBLIC_KEY: &str = include_str!("../../../tool/release/keys/sparkle.pub").trim_ascii();
/// How long an AppImage waits between looks at the feed.
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);

/// The app's updater, and how this build updates. Set only in a build that
/// can update itself.
pub struct Updates {
    /// The updater.
    pub updater: Entity<Updater>,
    /// How this build updates.
    pub backend: UpdateBackend,
}

impl Global for Updates {}

/// Starts the updater this build has, if it has one.
pub fn install(cx: &mut App) {
    let Some((release, backend)) = UpdateBackend::for_build(&Surroundings::read()) else {
        return;
    };
    match backend {
        UpdateBackend::Sparkle => {
            if let Some(updater) = sparkle_updater(cx) {
                cx.set_global(Updates { updater, backend });
            }
        }
        UpdateBackend::Flatpak => start_flatpak_updater(release, cx),
        UpdateBackend::AppImage { ref file } => {
            let updater = engine_updater(FEED_URL, SPARKLE_PUBLIC_KEY, &release, file, cx);
            cx.set_global(Updates { updater, backend });
        }
    }
}

/// The feed's entries for Linux.
fn linux_feed(feed: &str) -> AppcastSource {
    AppcastSource::new(feed).os("linux")
}

/// An engine for `current` that takes only releases signed with `key`. The
/// feed carries no hash beside a release, so its signature is what is
/// required.
fn signed_releases(current: &ReleaseVersion, key: &str) -> EngineConfig {
    EngineConfig::new(current.version().clone())
        .ed25519_public_key(key)
        .verification(Verification::Signature)
}

/// The updater of an AppImage: it looks at `feed` now and every hour,
/// downloads a newer release signed with `key` as soon as it finds one, and
/// puts it in place of `file` when the app quits or restarts.
pub fn engine_updater(feed: &str, key: &str, current: &ReleaseVersion, file: &Path, cx: &mut App) -> Entity<Updater> {
    let config = signed_releases(current, key).install_root(file);
    let updater = cx.new(|cx| Updater::new(linux_feed(feed), config, cx));
    cx.observe(&updater, |updater, cx| {
        if matches!(*updater.read(cx).status(), UpdateStatus::Available(_)) {
            updater.update(cx, |updater, cx| updater.download_and_install_on_quit(cx));
        }
    })
    .detach();
    let checked = updater.downgrade();
    cx.spawn(async move |cx| {
        loop {
            let looked = checked.update(cx, |updater, cx| {
                if !matches!(*updater.status(), UpdateStatus::Staged(_)) {
                    updater.check(cx);
                }
            });
            if looked.is_err() {
                return;
            }
            cx.background_executor().timer(CHECK_EVERY).await;
        }
    })
    .detach();
    updater
}

/// The updater over the Sparkle framework in the app bundle.
#[cfg(target_os = "macos")]
fn sparkle_updater(cx: &mut App) -> Option<Entity<Updater>> {
    use gpui_updater_sparkle::{SparkleDriver, SparkleOptions, StagedUpdatePolicy};

    // Sparkle checks, downloads and stages on its own schedule; the restart
    // into a staged update is the app's, from the title bar.
    let options = SparkleOptions::new().staged_updates(StagedUpdatePolicy::HostRelaunches);
    match SparkleDriver::load(options) {
        Ok(driver) => driver.map(|driver| cx.new(|cx| Updater::with_driver(driver, cx))),
        Err(error) => {
            tracing::error!(%error, "couldn't load Sparkle; this build won't update itself");
            None
        }
    }
}

/// Sparkle is macOS's.
#[cfg(not(target_os = "macos"))]
fn sparkle_updater(_: &mut App) -> Option<Entity<Updater>> {
    None
}

/// Starts the updater over the Flatpak portal, once the portal answers.
#[cfg(target_os = "linux")]
fn start_flatpak_updater(release: ReleaseVersion, cx: &mut App) {
    use std::sync::Arc;

    use futures_util::FutureExt as _;
    use gpui_updater::UpdateEngine;
    use tokio::sync::mpsc::unbounded_channel;

    use self::flatpak::FlatpakDriver;

    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let Some(portal) = flatpak::portal::connect(executor.clone()).await else {
            return;
        };
        // The portal reports commits, so the version to name comes from the feed.
        let engine = Arc::new(UpdateEngine::new(
            linux_feed(FEED_URL),
            signed_releases(&release, SPARKLE_PUBLIC_KEY),
        ));
        let reader = executor.clone();
        let read_version = move || {
            let engine = Arc::clone(&engine);
            reader
                .spawn(async move {
                    engine
                        .check()
                        .inspect_err(|error| tracing::warn!(%error, "couldn't read the newest release from the feed"))
                        .ok()
                        .flatten()
                        .map(|newest| newest.version)
                })
                .boxed()
        };
        let (quit, mut quits) = unbounded_channel();
        let driver = FlatpakDriver::new(portal, read_version, move || drop(quit.send(())), executor);
        cx.update(|cx| {
            let updater = cx.new(|cx| Updater::with_driver(driver, cx));
            cx.set_global(Updates {
                updater,
                backend: UpdateBackend::Flatpak,
            });
        });
        // The portal has started the new app: this one makes way for it.
        if quits.recv().await.is_some() {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// The Flatpak portal is Linux's.
#[cfg(not(target_os = "linux"))]
fn start_flatpak_updater(_: ReleaseVersion, _: &mut App) {}

/// The release a build was made as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseVersion(Version);

impl ReleaseVersion {
    /// The version the release build stamped into this binary. A build made
    /// by hand has none.
    #[must_use]
    pub fn stamped() -> Option<Self> {
        option_env!("LOAF_VERSION")?.parse().ok()
    }

    /// The version, as the updater compares it.
    #[must_use]
    pub const fn version(&self) -> &Version {
        &self.0
    }
}

impl FromStr for ReleaseVersion {
    type Err = semver::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

/// What a running build finds around it that decides how it updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surroundings {
    /// The release it was made as.
    pub release: Option<ReleaseVersion>,
    /// Whether its app bundle holds the Sparkle framework.
    pub sparkle_embedded: bool,
    /// The Flatpak it runs as.
    pub flatpak_id: Option<String>,
    /// The AppImage file it runs from.
    pub appimage: Option<PathBuf>,
}

impl Surroundings {
    /// Reads them from this process: its stamp, its bundle and its
    /// environment.
    #[must_use]
    pub fn read() -> Self {
        Self {
            release: ReleaseVersion::stamped(),
            sparkle_embedded: sparkle_framework().is_some_and(|framework| framework.exists()),
            flatpak_id: env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty()),
            appimage: env::var_os("APPIMAGE").filter(|file| !file.is_empty()).map(PathBuf::from),
        }
    }
}

/// Where the Sparkle framework sits in the app bundle this executable runs
/// from: `Contents/Frameworks`, beside the executable's `Contents/MacOS`.
fn sparkle_framework() -> Option<PathBuf> {
    let executable = env::current_exe().ok()?;
    let contents = executable.parent()?.parent()?;
    Some(contents.join("Frameworks").join("Sparkle.framework"))
}

/// How a build gets onto a newer release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateBackend {
    /// Sparkle, in the macOS app bundle.
    Sparkle,
    /// The Flatpak portal.
    Flatpak,
    /// The AppImage replaces its own file.
    AppImage {
        /// The AppImage.
        file: PathBuf,
    },
}

impl UpdateBackend {
    /// The backend for a build in `surroundings`, with the release it is.
    /// A build that was not stamped as a release has none, and neither has
    /// a release run from outside a bundle, a Flatpak or an AppImage.
    #[must_use]
    pub fn for_build(surroundings: &Surroundings) -> Option<(ReleaseVersion, Self)> {
        let release = surroundings.release.clone()?;
        let backend = if surroundings.sparkle_embedded {
            Self::Sparkle
        } else if surroundings.flatpak_id.is_some() {
            Self::Flatpak
        } else {
            Self::AppImage {
                file: surroundings.appimage.clone()?,
            }
        };
        Some((release, backend))
    }
}

#[cfg(test)]
mod unit_tests {
    use std::path::PathBuf;

    use super::{ReleaseVersion, Surroundings, UpdateBackend};

    /// A build of release 0.2.0 with nothing else around it.
    fn released() -> Surroundings {
        Surroundings {
            release: "0.2.0".parse().ok(),
            sparkle_embedded: false,
            flatpak_id: None,
            appimage: None,
        }
    }

    /// The backend alone, without the version it came with.
    fn backend(surroundings: &Surroundings) -> Option<UpdateBackend> {
        UpdateBackend::for_build(surroundings).map(|(_, backend)| backend)
    }

    #[test]
    fn an_unstamped_build_has_no_backend() {
        let surroundings = Surroundings {
            release: None,
            appimage: Some(PathBuf::from("/x/Loaf.AppImage")),
            ..released()
        };
        assert_eq!(backend(&surroundings), None);
    }

    #[test]
    fn a_mac_bundle_with_sparkle_uses_sparkle() {
        let surroundings = Surroundings {
            sparkle_embedded: true,
            ..released()
        };
        assert_eq!(
            UpdateBackend::for_build(&surroundings),
            Some(("0.2.0".parse::<ReleaseVersion>().unwrap(), UpdateBackend::Sparkle))
        );
    }

    #[test]
    fn a_flatpak_uses_the_portal() {
        let surroundings = Surroundings {
            flatpak_id: Some("moe.loaf.chat".to_owned()),
            ..released()
        };
        assert_eq!(backend(&surroundings), Some(UpdateBackend::Flatpak));
    }

    #[test]
    fn a_flatpak_wins_over_an_appimage_variable() {
        let surroundings = Surroundings {
            flatpak_id: Some("moe.loaf.chat".to_owned()),
            appimage: Some(PathBuf::from("/x/Loaf.AppImage")),
            ..released()
        };
        assert_eq!(backend(&surroundings), Some(UpdateBackend::Flatpak));
    }

    #[test]
    fn an_appimage_replaces_its_own_file() {
        let surroundings = Surroundings {
            appimage: Some(PathBuf::from("/x/Loaf.AppImage")),
            ..released()
        };
        assert_eq!(
            backend(&surroundings),
            Some(UpdateBackend::AppImage {
                file: PathBuf::from("/x/Loaf.AppImage")
            })
        );
    }

    #[test]
    fn a_stamped_build_run_bare_has_no_backend() {
        assert_eq!(backend(&released()), None);
    }

    #[test]
    fn a_stamp_that_is_no_version_is_refused() {
        assert!("0.2".parse::<ReleaseVersion>().is_err());
    }
}
