//! The account's audio settings: as the apps observe them, and as the
//! account's store keeps them between runs.

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::audio::{AudioDeviceId, AudioSettings, DeviceChoice, PersonVolume, Volume, VolumeOutOfRange};
use super::sdk::StoredAudio;
use crate::session::UserId;

/// The account's audio settings as they change. Settings replaced before
/// they were read are skipped.
#[derive(Debug)]
pub struct AudioSettingsChanges {
    /// The settings, as the account's calls publish them.
    settings: watch::Receiver<AudioSettings>,
}

impl AudioSettingsChanges {
    /// The settings `settings` receives, the ones it holds now first.
    pub(crate) fn new(mut settings: watch::Receiver<AudioSettings>) -> Self {
        settings.mark_changed();
        Self { settings }
    }

    /// Changes that have ended, for a sign-in that has.
    pub(crate) fn ended() -> Self {
        let (_, settings) = watch::channel(AudioSettings::default());
        Self { settings }
    }

    /// The settings now on the first call; each later call waits for a
    /// change. `None` once the account has been signed out.
    pub async fn next(&mut self) -> Option<AudioSettings> {
        self.settings.changed().await.ok()?;
        Some(self.settings.borrow_and_update().clone())
    }
}

/// What the store keeps of the audio settings: all of them but whether the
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
    /// The percent of each person whose volume isn't 100.
    volumes: Vec<(UserId, u8)>,
}

impl KeptSettings {
    /// What the store holds, read; `None` when it holds none, or what it
    /// holds can't be read.
    pub(crate) async fn load(stored: &StoredAudio) -> Option<Self> {
        let json = stored.read().await?;
        serde_json::from_slice(&json)
            .inspect_err(|error| tracing::warn!(%error, "couldn't read the kept audio settings"))
            .ok()
    }

    /// Has the store hold these. A store that won't take them is logged:
    /// the settings still apply until the app quits.
    async fn keep(&self, stored: &StoredAudio) {
        let kept = match serde_json::to_vec(self) {
            Ok(json) => stored.write(json).await,
            Err(error) => Err(error.into()),
        };
        if let Err(error) = kept {
            tracing::warn!(%error, "couldn't keep the audio settings");
        }
    }
}

impl From<&AudioSettings> for KeptSettings {
    /// What is kept of `settings`.
    fn from(settings: &AudioSettings) -> Self {
        Self {
            microphone_volume: settings.microphone_volume.percent(),
            playback_volume: settings.playback_volume.percent(),
            input: kept_device(&settings.input),
            output: kept_device(&settings.output),
            volumes: settings
                .volumes
                .iter()
                .map(|(person, volume)| (person.clone(), volume.percent()))
                .collect(),
        }
    }
}

impl TryFrom<KeptSettings> for AudioSettings {
    type Error = VolumeOutOfRange;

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
            input: device_choice(kept.input),
            output: device_choice(kept.output),
            volumes: Vec::new(),
        };
        for (person, percent) in kept.volumes {
            settings.set_volume_of(&person, PersonVolume::try_from(percent)?);
        }
        Ok(settings)
    }
}

/// The name kept for `choice`; `None` for the system's default.
fn kept_device(choice: &DeviceChoice) -> Option<String> {
    match choice {
        DeviceChoice::SystemDefault => None,
        DeviceChoice::Device(id) => Some(id.as_str().to_owned()),
    }
}

/// The choice a kept `name` stands for.
fn device_choice(name: Option<String>) -> DeviceChoice {
    name.map_or(DeviceChoice::SystemDefault, |name| {
        DeviceChoice::Device(AudioDeviceId::from(name))
    })
}

/// The settings the store holds; the defaults when it holds none, or what
/// it holds can't be read.
pub(crate) async fn load_settings(stored: &StoredAudio) -> AudioSettings {
    let Some(kept) = KeptSettings::load(stored).await else {
        return AudioSettings::default();
    };
    AudioSettings::try_from(kept)
        .inspect_err(|error| tracing::warn!(%error, "the kept audio settings hold a volume past its top"))
        .unwrap_or_default()
}

/// Has the store hold `settings` each time what is kept of them changes,
/// until nothing can change them. `kept` is what the store holds at the
/// start.
pub(crate) async fn keep_settings(stored: StoredAudio, mut settings: watch::Receiver<AudioSettings>) {
    let mut kept = KeptSettings::from(&*settings.borrow_and_update());
    while settings.changed().await.is_ok() {
        let latest = KeptSettings::from(&*settings.borrow_and_update());
        if latest != kept {
            latest.keep(&stored).await;
            kept = latest;
        }
    }
}
