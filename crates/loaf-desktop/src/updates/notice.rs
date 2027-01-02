//! What the shell shows for the updater's status: a notice in the title bar
//! while an update downloads or waits, and a banner for the failures a
//! person can do something about.

use gpui_updater::{ErrorKind, UpdateStatus};
use semver::Version;

use super::UpdateBackend;

/// How much of a download has arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProgress {
    /// This share of it, from 0 to 100.
    Known {
        /// The share, in hundredths.
        percent: u32,
    },
    /// The backend does not say: Sparkle reports no sizes.
    Unknown,
}

impl DownloadProgress {
    /// The share `downloaded` is of `total`.
    fn of(downloaded: u64, total: Option<u64>) -> Self {
        total
            .and_then(|total| downloaded.saturating_mul(100).checked_div(total))
            .and_then(|percent| u32::try_from(percent.min(100)).ok())
            .map_or(Self::Unknown, |percent| Self::Known { percent })
    }
}

/// What the title bar's update button stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateNotice {
    /// A newer release is downloading or being put in place.
    Downloading {
        /// The release.
        version: Version,
        /// How far the download is.
        progress: DownloadProgress,
    },
    /// A newer release is in place, and a restart runs it.
    Ready {
        /// The release.
        version: Version,
    },
    /// A newer release exists that only Flatpak itself can install.
    ThroughFlatpak {
        /// The release.
        version: Version,
    },
}

impl UpdateNotice {
    /// The notice for `status` on `backend`. `available` is the release the
    /// updater found, which a download in progress does not carry itself.
    #[must_use]
    pub fn of(backend: &UpdateBackend, status: &UpdateStatus, available: Option<&Version>) -> Option<Self> {
        match status {
            &UpdateStatus::Downloading { downloaded, total } => Some(Self::Downloading {
                version: available?.clone(),
                progress: DownloadProgress::of(downloaded, total),
            }),
            UpdateStatus::Installing => Some(Self::Downloading {
                version: available?.clone(),
                progress: DownloadProgress::Unknown,
            }),
            UpdateStatus::Staged(version) => Some(Self::Ready {
                version: version.clone(),
            }),
            // Flatpak refused to install it for the app. Every other backend
            // starts the download as soon as it finds a release.
            UpdateStatus::Available(version) if *backend == UpdateBackend::Flatpak => Some(Self::ThroughFlatpak {
                version: version.clone(),
            }),
            UpdateStatus::Idle
            | UpdateStatus::Checking
            | UpdateStatus::UpToDate
            | UpdateStatus::Available(_)
            | UpdateStatus::Errored(_)
            | _ => None,
        }
    }
}

/// The step of an update that was running when it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedStep {
    /// Finding, downloading or staging it, which nobody asked for by hand.
    Downloading,
    /// The restart the person pressed.
    Restarting,
}

/// A failure the shell tells the person about. A server that gives no
/// answer or a bad one is not among them: the updater tries again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateFailure {
    /// The download did not match its signature or its hash.
    NotVerified,
    /// The folder the AppImage is in cannot be written to.
    FolderNotWritable,
    /// The restart was pressed and the update did not go in.
    NotInstalled,
    /// Flatpak reported an error installing it.
    FlatpakFailed,
    /// Flatpak installed it and could not start the app again.
    NotRestarted,
}

impl UpdateFailure {
    /// The failure to show for `status` on `backend`, when it failed during
    /// `step`.
    #[must_use]
    pub fn of(backend: &UpdateBackend, status: &UpdateStatus, step: FailedStep) -> Option<Self> {
        let UpdateStatus::Errored(error) = status else {
            return None;
        };
        match (error.kind(), backend, step) {
            (ErrorKind::Network, _, _) => None,
            (ErrorKind::Verification, _, _) => Some(Self::NotVerified),
            // Under Flatpak the update is in place before the restart is offered.
            (_, &UpdateBackend::Flatpak, FailedStep::Restarting) => Some(Self::NotRestarted),
            (ErrorKind::Install, &UpdateBackend::Flatpak, FailedStep::Downloading) => Some(Self::FlatpakFailed),
            (_, _, FailedStep::Restarting) => Some(Self::NotInstalled),
            (
                ErrorKind::Permission | ErrorKind::Location,
                &UpdateBackend::AppImage { file: _ },
                FailedStep::Downloading,
            ) => Some(Self::FolderNotWritable),
            (_, _, FailedStep::Downloading) => None,
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use std::path::PathBuf;

    use gpui_updater::{ErrorKind, UpdateError, UpdateStatus};
    use semver::Version;

    use super::{DownloadProgress, FailedStep, UpdateFailure, UpdateNotice};
    use crate::updates::UpdateBackend;

    fn appimage() -> UpdateBackend {
        UpdateBackend::AppImage {
            file: PathBuf::from("/x/Loaf.AppImage"),
        }
    }

    fn next() -> Version {
        Version::new(0, 2, 1)
    }

    fn errored(kind: ErrorKind) -> UpdateStatus {
        UpdateStatus::Errored(UpdateError::new(kind, "the cause"))
    }

    #[test]
    fn checking_and_up_to_date_show_nothing() {
        for status in [UpdateStatus::Idle, UpdateStatus::Checking, UpdateStatus::UpToDate] {
            assert_eq!(UpdateNotice::of(&appimage(), &status, None), None);
        }
    }

    #[test]
    fn a_download_of_known_size_shows_its_share() {
        let status = UpdateStatus::Downloading {
            downloaded: 42_000_000,
            total: Some(100_000_000),
        };
        assert_eq!(
            UpdateNotice::of(&appimage(), &status, Some(&next())),
            Some(UpdateNotice::Downloading {
                version: next(),
                progress: DownloadProgress::Known { percent: 42 },
            })
        );
    }

    #[test]
    fn a_download_larger_than_four_gigabytes_keeps_its_share() {
        let status = UpdateStatus::Downloading {
            downloaded: 6_000_000_000,
            total: Some(8_000_000_000),
        };
        assert_eq!(
            UpdateNotice::of(&appimage(), &status, Some(&next())),
            Some(UpdateNotice::Downloading {
                version: next(),
                progress: DownloadProgress::Known { percent: 75 },
            })
        );
    }

    #[test]
    fn a_sparkle_download_has_no_share() {
        let status = UpdateStatus::Downloading {
            downloaded: 0,
            total: None,
        };
        assert_eq!(
            UpdateNotice::of(&UpdateBackend::Sparkle, &status, Some(&next())),
            Some(UpdateNotice::Downloading {
                version: next(),
                progress: DownloadProgress::Unknown,
            })
        );
    }

    #[test]
    fn installing_still_reads_as_downloading() {
        assert_eq!(
            UpdateNotice::of(&appimage(), &UpdateStatus::Installing, Some(&next())),
            Some(UpdateNotice::Downloading {
                version: next(),
                progress: DownloadProgress::Unknown,
            })
        );
    }

    #[test]
    fn a_staged_update_is_ready() {
        assert_eq!(
            UpdateNotice::of(&UpdateBackend::Sparkle, &UpdateStatus::Staged(next()), Some(&next())),
            Some(UpdateNotice::Ready { version: next() })
        );
    }

    #[test]
    fn an_update_flatpak_holds_back_goes_through_flatpak() {
        assert_eq!(
            UpdateNotice::of(&UpdateBackend::Flatpak, &UpdateStatus::Available(next()), Some(&next())),
            Some(UpdateNotice::ThroughFlatpak { version: next() })
        );
    }

    #[test]
    fn an_available_update_elsewhere_shows_nothing_yet() {
        assert_eq!(
            UpdateNotice::of(&appimage(), &UpdateStatus::Available(next()), Some(&next())),
            None
        );
    }

    #[test]
    fn a_network_failure_is_silent() {
        for step in [FailedStep::Downloading, FailedStep::Restarting] {
            for backend in [appimage(), UpdateBackend::Sparkle, UpdateBackend::Flatpak] {
                assert_eq!(UpdateFailure::of(&backend, &errored(ErrorKind::Network), step), None);
            }
        }
    }

    #[test]
    fn a_status_that_is_no_failure_has_none() {
        assert_eq!(
            UpdateFailure::of(&appimage(), &UpdateStatus::Staged(next()), FailedStep::Restarting),
            None
        );
    }

    #[test]
    fn a_bad_signature_is_not_verified() {
        assert_eq!(
            UpdateFailure::of(&appimage(), &errored(ErrorKind::Verification), FailedStep::Downloading),
            Some(UpdateFailure::NotVerified)
        );
    }

    #[test]
    fn an_unwritable_folder_says_so() {
        for kind in [ErrorKind::Permission, ErrorKind::Location] {
            assert_eq!(
                UpdateFailure::of(&appimage(), &errored(kind), FailedStep::Downloading),
                Some(UpdateFailure::FolderNotWritable)
            );
        }
    }

    #[test]
    fn a_failure_with_no_row_is_silent_while_downloading() {
        for kind in [
            ErrorKind::Metadata,
            ErrorKind::Unsupported,
            ErrorKind::Cancelled,
            ErrorKind::Other,
        ] {
            assert_eq!(
                UpdateFailure::of(&appimage(), &errored(kind), FailedStep::Downloading),
                None
            );
        }
        assert_eq!(
            UpdateFailure::of(
                &UpdateBackend::Sparkle,
                &errored(ErrorKind::Permission),
                FailedStep::Downloading
            ),
            None
        );
    }

    #[test]
    fn a_failed_restart_is_not_installed() {
        for kind in [ErrorKind::Install, ErrorKind::Permission, ErrorKind::Other] {
            assert_eq!(
                UpdateFailure::of(&UpdateBackend::Sparkle, &errored(kind), FailedStep::Restarting),
                Some(UpdateFailure::NotInstalled)
            );
        }
    }

    #[test]
    fn a_failed_flatpak_install_is_flatpaks() {
        assert_eq!(
            UpdateFailure::of(
                &UpdateBackend::Flatpak,
                &errored(ErrorKind::Install),
                FailedStep::Downloading
            ),
            Some(UpdateFailure::FlatpakFailed)
        );
    }

    #[test]
    fn a_failed_flatpak_restart_leaves_the_update_installed() {
        for kind in [ErrorKind::Install, ErrorKind::Other] {
            assert_eq!(
                UpdateFailure::of(&UpdateBackend::Flatpak, &errored(kind), FailedStep::Restarting),
                Some(UpdateFailure::NotRestarted)
            );
        }
    }
}
