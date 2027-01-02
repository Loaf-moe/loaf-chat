//! Updates: which release this build is, and how a build like it gets onto
//! a newer one.

// The engine installs an AppImage only on Linux.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod feed_tests;
// The portal is a Linux one; its driver is tested wherever the tests run.
#[cfg(any(target_os = "linux", test))]
pub mod flatpak;
pub mod notice;

use core::str::FromStr;
use core::time::Duration;
use std::env;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::{App, AppContext as _, BorrowAppContext as _, Entity, Global, Subscription};
use gpui_updater::{AppcastSource, EngineConfig, UpdateStatus, Updater, Verification};
use semver::Version;

use self::notice::{FailedStep, UpdateFailure, UpdateNotice};
use crate::quit;

/// The feed every release is listed in.
pub const FEED_URL: &str = "https://get.loaf.moe/appcast.xml";
/// The public half of the key every release is signed with.
pub const SPARKLE_PUBLIC_KEY: &str = include_str!("../../../tool/release/keys/sparkle.pub").trim_ascii();
/// How long an AppImage waits between looks at the feed.
const CHECK_EVERY: Duration = Duration::from_hours(1);

/// The app's updater, how this build updates, and what the shell shows of
/// it. Set only in a build that can update itself.
pub struct Updates {
    /// The updater.
    updater: Entity<Updater>,
    /// How this build updates.
    backend: UpdateBackend,
    /// The release this build is.
    current: Version,
    /// When the updater last found nothing newer.
    checked: Option<SystemTime>,
    /// The newest release the updater has named.
    version: Option<Version>,
    /// The step a failure would be in.
    step: FailedStep,
    /// The failure on show, and the release it is of.
    failure: Option<(UpdateFailure, Version)>,
    /// The release whose failure the person dismissed.
    dismissed: Option<Version>,
    /// Follows the updater for as long as the app runs.
    _following: Subscription,
}

impl Global for Updates {}

impl Updates {
    /// Keeps `updater` as the app's, for a build of `release` that updates
    /// through `backend`, and follows what it does.
    pub fn follow(updater: Entity<Updater>, backend: UpdateBackend, release: &ReleaseVersion, cx: &mut App) {
        let following = cx.observe(&updater, |_, cx| {
            // Every change of the updater is a change of this global, so
            // what draws from it observes one thing.
            cx.update_global(|updates: &mut Self, cx| updates.read_updater(cx));
        });
        cx.set_global(Self {
            updater,
            backend,
            current: release.version().clone(),
            checked: None,
            version: None,
            step: FailedStep::Downloading,
            failure: None,
            dismissed: None,
            _following: following,
        });
        cx.update_global(|updates: &mut Self, cx| updates.read_updater(cx));
    }

    /// Takes in what the updater now says.
    fn read_updater(&mut self, cx: &App) {
        let updater = self.updater.read(cx);
        let status = updater.status();
        let named = match status {
            UpdateStatus::Available(version) | UpdateStatus::Staged(version) => Some(version),
            UpdateStatus::Idle
            | UpdateStatus::Checking
            | UpdateStatus::UpToDate
            | UpdateStatus::Downloading {
                downloaded: _,
                total: _,
            }
            | UpdateStatus::Installing
            | UpdateStatus::Errored(_)
            | _ => updater.available().map(|release| &release.version),
        };
        if let Some(version) = named {
            self.version = Some(version.clone());
        }
        match status {
            UpdateStatus::Errored(_) => {
                let failure = UpdateFailure::of(&self.backend, status, self.step);
                if let (Some(failure), Some(version)) = (failure, self.version.clone())
                    && self.dismissed.as_ref() != Some(&version)
                {
                    self.failure = Some((failure, version));
                }
            }
            // In place: what failed no longer matters.
            UpdateStatus::Staged(_) => self.failure = None,
            // Nothing newer, so nothing failed either.
            UpdateStatus::UpToDate => {
                self.failure = None;
                self.checked = Some(SystemTime::now());
            }
            // Looking again doesn't undo what the last look found.
            UpdateStatus::Idle | UpdateStatus::Checking => {}
            UpdateStatus::Available(_)
            | UpdateStatus::Downloading {
                downloaded: _,
                total: _,
            }
            | UpdateStatus::Installing
            // Something newer was found, or the look failed: the build is
            // no longer known to be up to date.
            | _ => self.checked = None,
        }
        if !matches!(*status, UpdateStatus::Staged(_) | UpdateStatus::Errored(_)) {
            self.step = FailedStep::Downloading;
        }
    }

    /// What the title bar's update button shows; `None` draws no button.
    #[must_use]
    pub fn notice(&self, cx: &App) -> Option<UpdateNotice> {
        let updater = self.updater.read(cx);
        UpdateNotice::of(&self.backend, updater.status(), self.version.as_ref())
    }

    /// The release this build is.
    #[must_use]
    pub const fn current(&self) -> &Version {
        &self.current
    }

    /// When the updater last found nothing newer than this build.
    #[must_use]
    pub const fn checked(&self) -> Option<SystemTime> {
        self.checked
    }

    /// Whether the updater is looking for a newer release now.
    #[must_use]
    pub fn is_checking(&self, cx: &App) -> bool {
        matches!(*self.updater.read(cx).status(), UpdateStatus::Checking)
    }

    /// Whether this build looks for a release when asked to. A Flatpak is
    /// told of one by the portal, which takes no asking.
    #[must_use]
    pub fn checks_when_asked(&self) -> bool {
        self.backend != UpdateBackend::Flatpak
    }

    /// Looks for a newer release now. Sparkle looks as it does on its own
    /// schedule, which shows none of its own windows.
    pub fn check(cx: &mut App) {
        let Some(updater) = cx.try_global::<Self>().map(|known| known.updater.clone()) else {
            return;
        };
        updater.update(cx, |updater, cx| {
            #[cfg(target_os = "macos")]
            if let Some(sparkle) = updater.driver_mut::<gpui_updater_sparkle::SparkleDriver>() {
                sparkle.check_in_background();
                return;
            }
            updater.check(cx);
        });
    }

    /// The failure the person should know of, and the release it is of.
    #[must_use]
    pub const fn failure(&self) -> Option<&(UpdateFailure, Version)> {
        self.failure.as_ref()
    }

    /// Takes the failure on show away, for good for its release.
    pub fn dismiss_failure(cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        cx.update_global(|updates: &mut Self, _| {
            if let Some((_, version)) = updates.failure.take() {
                updates.dismissed = Some(version);
            }
        });
    }

    /// Leaves the call, if any, then installs the update in place and
    /// starts the app again. A failure from here on is one of the restart.
    /// A restart already under way is not asked for again.
    pub fn restart(cx: &mut App) {
        if cx
            .try_global::<Self>()
            .is_none_or(|known| known.step == FailedStep::Restarting)
        {
            return;
        }
        cx.update_global(|updates: &mut Self, _| updates.step = FailedStep::Restarting);
        quit::leave_call_then(cx, |cx| {
            let updater = cx.global::<Self>().updater.clone();
            updater.update(cx, Updater::restart);
        });
    }
}

/// Starts the updater this build has, if it has one. Windows's has none.
pub fn start(cx: &mut App) {
    if cfg!(target_os = "windows") {
        return;
    }
    let Some((release, backend)) = UpdateBackend::for_build(&Surroundings::read()) else {
        return;
    };
    match backend {
        UpdateBackend::Sparkle => {
            if let Some(updater) = sparkle_updater(cx) {
                Updates::follow(updater, backend, &release, cx);
            }
        }
        UpdateBackend::Flatpak => start_flatpak_updater(release, cx),
        UpdateBackend::AppImage { file } => {
            let updater = engine_updater(FEED_URL, SPARKLE_PUBLIC_KEY, &release, &file, cx);
            Updates::follow(updater, UpdateBackend::AppImage { file }, &release, cx);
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
            updater.update(cx, Updater::download_and_install_on_quit);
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
    use alloc::sync::Arc;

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
        let quit_app = move || {
            if quit.send(()).is_err() {
                tracing::debug!("the app was already quitting when the update's relaunch asked it to");
            }
        };
        let driver = FlatpakDriver::new(portal, read_version, quit_app, executor);
        cx.update(|cx| {
            let updater = cx.new(|cx| Updater::with_driver(driver, cx));
            Updates::follow(updater, UpdateBackend::Flatpak, &release, cx);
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
            appimage: env::var_os("APPIMAGE")
                .filter(|file| !file.is_empty())
                .map(PathBuf::from),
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
        "0.2".parse::<ReleaseVersion>().unwrap_err();
    }
}
