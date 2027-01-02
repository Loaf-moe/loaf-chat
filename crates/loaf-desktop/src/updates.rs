//! Updates: which release this build is, and how a build like it gets onto
//! a newer one.

pub mod flatpak;
pub mod notice;

use core::str::FromStr;
use std::env;
use std::path::PathBuf;

use semver::Version;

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
