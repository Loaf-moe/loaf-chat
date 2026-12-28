//! The app's settings in `settings.json` in the data folder.

use core::fmt::Display;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use loaf_core::ports::settings_store::{SettingsStore, SettingsStoreError};
use loaf_core::settings::{AppSettings, Appearance, DevMode, LinkPreviews, Motion};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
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
    async fn read(&self) -> Result<Option<AppSettings>, SettingsStoreError> {
        let path = self.path.clone();
        spawn_blocking(move || read(&path))
            .await
            .map_err(|error| SettingsStoreError::CouldntRead {
                message: error.to_string(),
            })?
    }

    async fn write(&self, settings: &AppSettings) -> Result<(), SettingsStoreError> {
        let path = self.path.clone();
        let kept = Kept::from(settings);
        spawn_blocking(move || write(&path, &kept))
            .await
            .map_err(|error| SettingsStoreError::CouldntWrite {
                message: error.to_string(),
            })?
    }
}

/// The settings at `path`; `None` when there's no file.
fn read(path: &Path) -> Result<Option<AppSettings>, SettingsStoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SettingsStoreError::CouldntRead {
                message: format!("{}: {error}", path.display()),
            });
        }
    };
    let kept: Kept = serde_json::from_slice(&bytes).map_err(|error| SettingsStoreError::Unreadable {
        cause: format!("{}: {error}", path.display()),
    })?;
    Ok(Some(kept.into()))
}

/// Replaces the file at `path` with `kept`, whole: a finished temp file
/// beside it is renamed over it.
fn write(path: &Path, kept: &Kept) -> Result<(), SettingsStoreError> {
    let couldnt = |error: &dyn Display| SettingsStoreError::CouldntWrite {
        message: format!("{}: {error}", path.display()),
    };
    let json = serde_json::to_vec_pretty(kept).map_err(|error| couldnt(&error))?;
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let mut file = NamedTempFile::new_in(folder).map_err(|error| couldnt(&error))?;
    file.write_all(&json).map_err(|error| couldnt(&error))?;
    file.as_file().sync_all().map_err(|error| couldnt(&error))?;
    file.persist(path).map_err(|error| couldnt(&error.error))?;
    Ok(())
}

/// The file's shape. Fields a later version adds are skipped on read.
#[derive(Serialize, Deserialize)]
struct Kept {
    /// The appearance picked; absent until one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    appearance: Option<KeptAppearance>,
    /// The motion picked; absent until one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion: Option<KeptMotion>,
    /// Whether link previews are on; absent until picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link_previews: Option<KeptLinkPreviews>,
    /// Whether dev mode is on; absent until picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dev_mode: Option<KeptDevMode>,
}

/// Whether dev mode is on, as the file names it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum KeptDevMode {
    /// `"on"`.
    On,
    /// `"off"`.
    Off,
}

impl From<DevMode> for KeptDevMode {
    fn from(dev_mode: DevMode) -> Self {
        match dev_mode {
            DevMode::On => Self::On,
            DevMode::Off => Self::Off,
        }
    }
}

impl From<KeptDevMode> for DevMode {
    fn from(kept: KeptDevMode) -> Self {
        match kept {
            KeptDevMode::On => Self::On,
            KeptDevMode::Off => Self::Off,
        }
    }
}

/// Whether link previews are on, as the file names it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum KeptLinkPreviews {
    /// `"on"`.
    On,
    /// `"off"`.
    Off,
}

impl From<LinkPreviews> for KeptLinkPreviews {
    fn from(link_previews: LinkPreviews) -> Self {
        match link_previews {
            LinkPreviews::On => Self::On,
            LinkPreviews::Off => Self::Off,
        }
    }
}

impl From<KeptLinkPreviews> for LinkPreviews {
    fn from(kept: KeptLinkPreviews) -> Self {
        match kept {
            KeptLinkPreviews::On => Self::On,
            KeptLinkPreviews::Off => Self::Off,
        }
    }
}

/// An appearance, as the file names it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum KeptAppearance {
    /// `"light"`.
    Light,
    /// `"dark"`.
    Dark,
    /// `"system"`.
    System,
}

impl From<&AppSettings> for Kept {
    fn from(settings: &AppSettings) -> Self {
        Self {
            appearance: settings.appearance.map(KeptAppearance::from),
            motion: settings.motion.map(KeptMotion::from),
            link_previews: settings.link_previews.map(KeptLinkPreviews::from),
            dev_mode: settings.dev_mode.map(KeptDevMode::from),
        }
    }
}

impl From<Kept> for AppSettings {
    fn from(kept: Kept) -> Self {
        Self {
            appearance: kept.appearance.map(Appearance::from),
            motion: kept.motion.map(Motion::from),
            link_previews: kept.link_previews.map(LinkPreviews::from),
            dev_mode: kept.dev_mode.map(DevMode::from),
        }
    }
}

impl From<Appearance> for KeptAppearance {
    fn from(appearance: Appearance) -> Self {
        match appearance {
            Appearance::Light => Self::Light,
            Appearance::Dark => Self::Dark,
            Appearance::System => Self::System,
        }
    }
}

impl From<KeptAppearance> for Appearance {
    fn from(kept: KeptAppearance) -> Self {
        match kept {
            KeptAppearance::Light => Self::Light,
            KeptAppearance::Dark => Self::Dark,
            KeptAppearance::System => Self::System,
        }
    }
}

/// A motion, as the file names it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum KeptMotion {
    /// `"full"`.
    Full,
    /// `"reduced"`.
    Reduced,
    /// `"system"`.
    System,
}

impl From<Motion> for KeptMotion {
    fn from(motion: Motion) -> Self {
        match motion {
            Motion::Full => Self::Full,
            Motion::Reduced => Self::Reduced,
            Motion::System => Self::System,
        }
    }
}

impl From<KeptMotion> for Motion {
    fn from(kept: KeptMotion) -> Self {
        match kept {
            KeptMotion::Full => Self::Full,
            KeptMotion::Reduced => Self::Reduced,
            KeptMotion::System => Self::System,
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt as _;

    use loaf_core::ports::settings_store::{SettingsStore as _, SettingsStoreError};
    use loaf_core::settings::{AppSettings, Appearance, DevMode, LinkPreviews, Motion};
    use tempfile::TempDir;

    use super::SettingsFile;

    fn dark() -> AppSettings {
        AppSettings {
            appearance: Some(Appearance::Dark),
            ..AppSettings::default()
        }
    }

    /// Every motion, each with an appearance picked too.
    fn motions() -> [AppSettings; 3] {
        [Motion::Full, Motion::Reduced, Motion::System].map(|motion| AppSettings {
            motion: Some(motion),
            ..dark()
        })
    }

    #[tokio::test]
    async fn no_file_is_no_settings() {
        let dir = TempDir::new().unwrap();

        let read = SettingsFile::new(dir.path()).read().await;

        assert_eq!(read, Ok(None));
    }

    #[tokio::test]
    async fn written_settings_read_back() {
        let dir = TempDir::new().unwrap();
        let file = SettingsFile::new(dir.path());

        file.write(&dark()).await.unwrap();

        assert_eq!(file.read().await, Ok(Some(dark())));
    }

    #[tokio::test]
    async fn a_write_leaves_only_the_settings_file() {
        let dir = TempDir::new().unwrap();

        SettingsFile::new(dir.path()).write(&dark()).await.unwrap();

        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
    }

    #[tokio::test]
    async fn the_file_names_appearances_in_lowercase() {
        let dir = TempDir::new().unwrap();

        SettingsFile::new(dir.path()).write(&dark()).await.unwrap();

        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
        assert_eq!(json, serde_json::json!({ "appearance": "dark" }));
    }

    #[tokio::test]
    async fn a_picked_motion_reads_back() {
        let dir = TempDir::new().unwrap();
        let file = SettingsFile::new(dir.path());
        for settings in motions() {
            file.write(&settings).await.unwrap();

            assert_eq!(file.read().await, Ok(Some(settings)));
        }
    }

    #[tokio::test]
    async fn picked_link_previews_read_back_named_in_lowercase() {
        let dir = TempDir::new().unwrap();
        let file = SettingsFile::new(dir.path());
        for (link_previews, name) in [(LinkPreviews::On, "on"), (LinkPreviews::Off, "off")] {
            let settings = AppSettings {
                link_previews: Some(link_previews),
                ..AppSettings::default()
            };
            file.write(&settings).await.unwrap();

            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
            assert_eq!(json, serde_json::json!({ "link_previews": name }));
            assert_eq!(file.read().await, Ok(Some(settings)));
        }
    }

    #[tokio::test]
    async fn a_picked_dev_mode_reads_back_named_in_lowercase() {
        let dir = TempDir::new().unwrap();
        let file = SettingsFile::new(dir.path());
        for (dev_mode, name) in [(DevMode::On, "on"), (DevMode::Off, "off")] {
            let settings = AppSettings {
                dev_mode: Some(dev_mode),
                ..AppSettings::default()
            };
            file.write(&settings).await.unwrap();

            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
            assert_eq!(json, serde_json::json!({ "dev_mode": name }));
            assert_eq!(file.read().await, Ok(Some(settings)));
        }
    }

    #[tokio::test]
    async fn the_file_names_motions_in_lowercase() {
        let dir = TempDir::new().unwrap();
        let file = SettingsFile::new(dir.path());
        for (settings, name) in motions().into_iter().zip(["full", "reduced", "system"]) {
            file.write(&settings).await.unwrap();

            let json: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
            assert_eq!(json, serde_json::json!({ "appearance": "dark", "motion": name }));
        }
    }

    #[tokio::test]
    async fn fields_a_later_version_adds_are_skipped() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("settings.json"), r#"{"appearance":"dark","later":1}"#).unwrap();

        let read = SettingsFile::new(dir.path()).read().await;

        assert_eq!(read, Ok(Some(dark())));
    }

    #[tokio::test]
    async fn a_file_that_isnt_json_is_unreadable_and_named() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "not json").unwrap();

        let read = SettingsFile::new(dir.path()).read().await;

        let Err(SettingsStoreError::Unreadable { cause }) = read else {
            panic!("{read:?}");
        };
        assert!(cause.starts_with(&path.display().to_string()), "{cause}");
    }

    #[tokio::test]
    async fn an_appearance_this_app_doesnt_know_is_unreadable() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("settings.json"), r#"{"appearance":"sepia"}"#).unwrap();

        let read = SettingsFile::new(dir.path()).read().await;

        assert!(
            matches!(read, Err(SettingsStoreError::Unreadable { cause: _ })),
            "{read:?}"
        );
    }

    #[tokio::test]
    async fn a_folder_that_isnt_there_cant_be_written_and_is_named() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("missing");

        let written = SettingsFile::new(&missing).write(&dark()).await;

        let Err(SettingsStoreError::CouldntWrite { message }) = written else {
            panic!("{written:?}");
        };
        assert!(message.starts_with(&missing.display().to_string()), "{message}");
    }

    #[tokio::test]
    async fn a_failed_write_keeps_the_settings_that_were() {
        let dir = TempDir::new().unwrap();
        let file = SettingsFile::new(dir.path());
        file.write(&dark()).await.unwrap();
        fs::set_permissions(dir.path(), Permissions::from_mode(0o555)).unwrap();

        let written = file
            .write(&AppSettings {
                appearance: Some(Appearance::Light),
                ..AppSettings::default()
            })
            .await;

        fs::set_permissions(dir.path(), Permissions::from_mode(0o755)).unwrap();
        assert!(
            matches!(written, Err(SettingsStoreError::CouldntWrite { message: _ })),
            "{written:?}"
        );
        assert_eq!(file.read().await, Ok(Some(dark())));
    }
}
