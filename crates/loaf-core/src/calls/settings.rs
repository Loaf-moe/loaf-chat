//! The account's call settings: as the apps observe them, and as the
//! account's store keeps them between runs.

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::audio::{AudioSettings, DeviceName, PercentOutOfRange, PersonVolume, Volume};
use super::sdk::StoredAudio;
use crate::session::UserId;

/// The account's call settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallSettings {
    /// Whether this device's microphone is muted.
    pub muted: bool,
    /// How loud the microphone is sent.
    pub microphone_volume: Volume,
    /// How loud every call is heard.
    pub playback_volume: Volume,
    /// What is captured from.
    pub input: DeviceChoice,
    /// What is played on.
    pub output: DeviceChoice,
    /// Which camera is captured from.
    pub camera: CameraChoice,
    /// How loud each person is heard.
    pub volumes: PersonVolumes,
}

impl CallSettings {
    /// How loud `person` is heard: 100% unless it was set.
    #[must_use]
    pub fn volume_of(&self, person: &UserId) -> PersonVolume {
        self.volumes.of(person)
    }

    /// What `person` is played at: the playback volume times their own.
    #[must_use]
    pub fn played_volume_of(&self, person: &UserId) -> PlayedVolume {
        self.playback_volume.played_with(self.volume_of(person))
    }
}

/// The account's call settings as they change. Settings replaced before
/// they were read are skipped.
#[derive(Debug)]
pub struct CallSettingsChanges {
    /// The settings, as the account's calls publish them.
    settings: watch::Receiver<CallSettings>,
}

impl CallSettingsChanges {
    /// The settings `settings` receives, the ones it holds now first.
    pub(crate) fn new(mut settings: watch::Receiver<CallSettings>) -> Self {
        settings.mark_changed();
        Self { settings }
    }

    /// The settings now on the first call; each later call waits for a
    /// change. `None` once the account has been signed out.
    pub async fn next(&mut self) -> Option<CallSettings> {
        self.settings.changed().await.ok()?;
        Some(self.settings.borrow_and_update().clone())
    }
}

/// What the store keeps of the call settings: all of them but whether the
/// microphone is muted, which starts live with the app.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptSettings {
    /// The microphone's volume, in percent.
    microphone_volume: u8,
    /// The playback volume, in percent.
    playback_volume: u8,
    /// The name of the chosen input; `None` for the system's default.
    input: Option<String>,
    /// The name of the chosen output; `None` for the system's default.
    output: Option<String>,
    /// The name of the chosen camera; `None` for the system's default,
    /// and in what was kept before there were cameras.
    #[serde(default)]
    camera: Option<String>,
    /// The percent of each person whose volume isn't 100.
    volumes: Vec<(UserId, u8)>,
}

impl KeptSettings {
    /// What the store holds, read; `None` when it holds none, or what it
    /// holds can't be read.
    pub(crate) async fn load(stored: &StoredSettings) -> Option<Self> {
        let json = stored.read().await?;
        serde_json::from_slice(&json)
            .inspect_err(|error| tracing::warn!(%error, "the kept audio settings aren't valid JSON"))
            .inspect_err(|error| tracing::warn!(%error, "couldn't read the kept call settings"))
            .ok()
    }

    /// Has the store hold these. A store that won't take them is logged:
    /// the settings still apply until the app quits.
    async fn keep(&self, stored: &StoredSettings) {
        let kept = match serde_json::to_vec(self) {
            Ok(json) => stored.write(json).await,
            Err(error) => Err(error.into()),
        };
        if let Err(error) = kept {
            tracing::warn!(%error, "couldn't keep the call settings");
        }
    }
}

impl From<&CallSettings> for KeptSettings {
    /// What is kept of `settings`.
    fn from(settings: &CallSettings) -> Self {
        Self {
            microphone_volume: settings.microphone_volume.percent(),
            playback_volume: settings.playback_volume.percent(),
            input: settings.input.device().map(|name| name.as_str().to_owned()),
            output: settings.output.device().map(|name| name.as_str().to_owned()),
            camera: match &settings.camera {
                CameraChoice::SystemDefault => None,
                CameraChoice::Camera(id) => Some(id.as_str().to_owned()),
            },
            camera: kept_camera(&settings.camera),
            volumes: settings
                .volumes
                .iter()
                .map(|(person, volume)| (person.clone(), volume.percent()))
                .collect(),
        }
    }
}

impl TryFrom<KeptSettings> for AudioSettings {
    type Error = PercentOutOfRange;
impl TryFrom<KeptSettings> for CallSettings {

    /// The settings `kept` holds, with the microphone live.
    ///
    /// # Errors
    ///
    /// A kept volume is past its top.
    fn try_from(kept: KeptSettings) -> Result<Self, Self::Error> {
        let mut settings = Self {
            muted: false,
            microphone_volume: Volume::try_from(kept.microphone_volume)?,
            playback_volume: Volume::try_from(kept.playback_volume)?,
            input: kept.input.map(DeviceName::from).into(),
            output: kept.output.map(DeviceName::from).into(),
            camera: kept.camera.map_or(CameraChoice::SystemDefault, |name| {
                CameraChoice::Camera(CameraId::from(name))
            }),
            volumes: Vec::new(),
            camera: camera_choice(kept.camera),
            volumes: PersonVolumes::default(),
        };
        for (person, percent) in kept.volumes {
            settings.volumes.set(&person, PersonVolume::try_from(percent)?);
        }
        Ok(settings)
    }
}

/// The settings the store holds; the defaults when it holds none, or what
/// it holds can't be read.
pub(crate) async fn load_settings(stored: &StoredSettings) -> CallSettings {
    let Some(kept) = KeptSettings::load(stored).await else {
        return CallSettings::default();
    };
    CallSettings::try_from(kept)
        .inspect_err(|error| tracing::warn!(%error, "the kept call settings hold a volume past its top"))
        .unwrap_or_default()
}

/// Has the store hold `settings` each time what is kept of them changes,
/// until nothing can change them.
pub(crate) async fn keep_settings(stored: StoredAudio, mut settings: watch::Receiver<AudioSettings>) {
pub(crate) async fn keep_settings(stored: StoredSettings, mut settings: watch::Receiver<CallSettings>) {
    let mut kept = KeptSettings::from(&*settings.borrow_and_update());
    while settings.changed().await.is_ok() {
        let latest = KeptSettings::from(&*settings.borrow_and_update());
        if latest != kept {
            latest.keep(&stored).await;
            kept = latest;
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn settings_kept_before_cameras_load_with_the_default_camera() {
        let kept_before_cameras = r#"{
            "microphone_volume": 40,
            "playback_volume": 70,
            "input": "Headset",
            "output": null,
            "volumes": [["@myra:example.org", 150]]
        }"#;

        let kept: KeptSettings = serde_json::from_str(kept_before_cameras).unwrap();
        let settings = CallSettings::try_from(kept).unwrap();

        assert_eq!(settings.camera, CameraChoice::SystemDefault);
        assert_eq!(settings.microphone_volume.percent(), 40);
        assert_eq!(settings.playback_volume.percent(), 70);
        assert_eq!(
            settings.input,
            DeviceChoice::Device(AudioDeviceId::from("Headset".to_owned()))
        );
        assert_eq!(settings.output, DeviceChoice::SystemDefault);
        let myra = UserId::try_from("@myra:example.org").unwrap();
        assert_eq!(settings.volume_of(&myra).percent(), 150);
    }

    #[test]
    fn a_chosen_camera_is_kept() {
        let chosen = CallSettings {
            camera: CameraChoice::Camera(CameraId::from("FaceTime HD Camera".to_owned())),
            ..CallSettings::default()
        };

        let json = serde_json::to_vec(&KeptSettings::from(&chosen)).unwrap();
        let kept: KeptSettings = serde_json::from_slice(&json).unwrap();

        assert_eq!(CallSettings::try_from(kept).unwrap(), chosen);
    }
}
