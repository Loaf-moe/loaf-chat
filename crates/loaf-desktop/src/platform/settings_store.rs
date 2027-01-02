//! The app's settings in `settings.json` in the data folder.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use loaf_core::ports::settings_store::{SettingsReadError, SettingsStore, SettingsWriteError};
use loaf_core::settings::{AppSettings, Mode, Motion};
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

/// The settings file, in the data folder.
pub struct SettingsFile {
    /// Where it is.
    path: PathBuf,
}

impl SettingsFile {
    /// The settings file in `data_dir`.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join("settings.json"),
        }
    }
}

#[async_trait]
impl SettingsStore for SettingsFile {
    async fn read(&self) -> Result<Option<AppSettings>, SettingsReadError> {
        let path = self.path.clone();
        spawn_blocking(move || read(&path))
            .await
            .map_err(SettingsReadError::new)?
    }

    async fn write(&self, settings: AppSettings) -> Result<(), SettingsWriteError> {
        let path = self.path.clone();
        spawn_blocking(move || write(&path, settings))
            .await
            .map_err(io::Error::other)
            .flatten()
            .map_err(SettingsWriteError::new)
    }
}

/// The settings at `path`; `None` when there's no file.
fn read(path: &Path) -> Result<Option<AppSettings>, SettingsReadError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SettingsReadError::new(error));
        }
    };
    let file: FileSettings = serde_json::from_slice(&bytes).map_err(SettingsReadError::new)?;
    Ok(Some(file.into()))
}

/// Replaces the file at `path` with `settings`, whole: a finished file
/// beside it is renamed over it.
fn write(path: &Path, settings: AppSettings) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(&FileSettings::from(settings))?;
    let finished = path.with_extension("json.new");
    let written = File::create(&finished).and_then(|mut file| {
        file.write_all(&json)?;
        file.sync_all()
    });
    written.and_then(|()| fs::rename(&finished, path)).inspect_err(|_| {
        // What was written of it is no use; the failure to report is the first.
        drop(fs::remove_file(&finished));
    })
}

/// The file's shape. A setting the file leaves out follows the system, and
/// fields a later version adds are skipped.
#[derive(Serialize, Deserialize)]
struct FileSettings {
    /// Light or dark.
    #[serde(default)]
    mode: FileMode,
    /// Whether changes move.
    #[serde(default)]
    motion: FileMotion,
}

/// A mode, as the file names it.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FileMode {
    /// `"light"`.
    Light,
    /// `"dark"`.
    Dark,
    /// `"system"`.
    #[default]
    System,
}

/// A motion, as the file names it.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FileMotion {
    /// `"full"`.
    Full,
    /// `"reduced"`.
    Reduced,
    /// `"system"`.
    #[default]
    System,
}

impl From<AppSettings> for FileSettings {
    fn from(settings: AppSettings) -> Self {
        Self {
            mode: match settings.mode {
                Mode::Light => FileMode::Light,
                Mode::Dark => FileMode::Dark,
                Mode::System => FileMode::System,
            },
            motion: match settings.motion {
                Motion::Full => FileMotion::Full,
                Motion::Reduced => FileMotion::Reduced,
                Motion::System => FileMotion::System,
            },
        }
    }
}

impl From<FileSettings> for AppSettings {
    fn from(file: FileSettings) -> Self {
        Self {
            mode: match file.mode {
                FileMode::Light => Mode::Light,
                FileMode::Dark => Mode::Dark,
                FileMode::System => Mode::System,
            },
            motion: match file.motion {
                FileMotion::Full => Motion::Full,
                FileMotion::Reduced => Motion::Reduced,
                FileMotion::System => Motion::System,
            },
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs;
    #[cfg(unix)]
    use std::fs::Permissions;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    #[cfg(unix)]
    use loaf_core::ports::settings_store::SettingsWriteError;
    use loaf_core::ports::settings_store::{SettingsReadError, SettingsStore as _};
    use loaf_core::settings::{AppSettings, Mode, Motion};
    use tempfile::TempDir;

    use super::SettingsFile;

    /// What the system says of a file or folder this user may not use.
    #[cfg(unix)]
    const DENIED: &str = "Permission denied (os error 13)";

    fn dark_and_reduced() -> AppSettings {
        AppSettings {
            mode: Mode::Dark,
            motion: Motion::Reduced,
        }
    }

    /// A data folder whose settings file holds `json`.
    fn folder_holding(json: &str) -> TempDir {
        let folder = TempDir::new().unwrap();
        fs::write(folder.path().join("settings.json"), json).unwrap();
        folder
    }

    #[tokio::test]
    async fn no_file_reads_as_nothing_kept() {
        let folder = TempDir::new().unwrap();

        assert_eq!(SettingsFile::new(folder.path()).read().await, Ok(None));
    }

    #[tokio::test]
    async fn every_choice_written_is_read_back() {
        let folder = TempDir::new().unwrap();
        let file = SettingsFile::new(folder.path());
        for mode in [Mode::Light, Mode::Dark, Mode::System] {
            for motion in [Motion::Full, Motion::Reduced, Motion::System] {
                let settings = AppSettings { mode, motion };

                file.write(settings).await.unwrap();

                assert_eq!(file.read().await, Ok(Some(settings)));
            }
        }
    }

    #[tokio::test]
    async fn a_setting_the_file_leaves_out_follows_the_system() {
        let folder = folder_holding(r#"{"mode": "dark"}"#);

        let kept = SettingsFile::new(folder.path()).read().await;

        assert_eq!(
            kept,
            Ok(Some(AppSettings {
                mode: Mode::Dark,
                motion: Motion::System
            }))
        );
    }

    #[tokio::test]
    async fn a_field_this_version_doesnt_know_is_skipped() {
        let folder = folder_holding(r#"{"mode": "dark", "motion": "reduced", "density": "cosy"}"#);

        let kept = SettingsFile::new(folder.path()).read().await;

        assert_eq!(kept, Ok(Some(dark_and_reduced())));
    }

    #[tokio::test]
    async fn a_file_that_isnt_json_fails_with_the_parsers_cause() {
        let folder = folder_holding("{\n  \"mode\": \"dark\",\n}");

        let kept = SettingsFile::new(folder.path()).read().await;

        assert_eq!(
            kept,
            Err(SettingsReadError {
                cause: "trailing comma at line 3 column 1".to_owned()
            })
        );
    }

    #[tokio::test]
    async fn a_value_this_version_doesnt_know_fails_and_names_it() {
        let folder = folder_holding(r#"{"mode": "sepia"}"#);

        let cause = SettingsFile::new(folder.path()).read().await.unwrap_err().cause;

        assert!(cause.contains("unknown variant `sepia`"), "{cause}");
    }

    // Taking a file's permissions away is how Unix refuses its owner.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_cant_be_opened_fails_with_the_systems_cause() {
        let folder = folder_holding("{}");
        fs::set_permissions(folder.path().join("settings.json"), Permissions::from_mode(0o000)).unwrap();

        let kept = SettingsFile::new(folder.path()).read().await;

        assert_eq!(
            kept,
            Err(SettingsReadError {
                cause: DENIED.to_owned()
            })
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_that_cant_be_written_fails_with_the_systems_cause_and_keeps_the_file() {
        let folder = TempDir::new().unwrap();
        let file = SettingsFile::new(folder.path());
        file.write(dark_and_reduced()).await.unwrap();
        fs::set_permissions(folder.path(), Permissions::from_mode(0o555)).unwrap();

        let written = file.write(AppSettings::default()).await;

        fs::set_permissions(folder.path(), Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            written,
            Err(SettingsWriteError {
                cause: DENIED.to_owned()
            })
        );
        assert_eq!(file.read().await, Ok(Some(dark_and_reduced())));
    }

    #[tokio::test]
    async fn a_data_folder_that_is_missing_fails_the_write() {
        let folder = TempDir::new().unwrap();
        let file = SettingsFile::new(&folder.path().join("gone"));

        let cause = file.write(AppSettings::default()).await.unwrap_err().cause;

        // The system's own words for a folder that isn't there.
        let missing = if cfg!(target_os = "windows") {
            "cannot find the path"
        } else {
            "No such file or directory"
        };
        assert!(cause.contains(missing), "{cause}");
    }
}
