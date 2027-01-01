//! The account's call settings: as the apps observe them, and as the
//! account's store keeps them between runs.

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::audio::{
    DeviceChoice, DeviceName, MicrophoneProcessing, PercentOutOfRange, PersonVolume, PersonVolumes, PlayedVolume,
    Volume,
};
use super::camera::{CameraChoice, CameraId};
use super::sdk::StoredSettings;
use super::share::{ShareCursor, ShareFrameRate, ShareQuality, ShareResolution, ShareSound};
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
    /// How a screen share is sent.
    pub share: ShareQuality,
    /// What the microphone's sound goes through before it is sent.
    pub microphone_processing: MicrophoneProcessing,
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
    /// How a screen share is sent; `None` in what was kept before there
    /// were shares.
    #[serde(default)]
    share: Option<KeptShare>,
    /// What the microphone's sound goes through; `None` in what was kept
    /// before it could be switched.
    #[serde(default)]
    microphone_processing: Option<KeptProcessing>,
    /// The percent of each person whose volume isn't 100.
    volumes: Vec<(UserId, u8)>,
}

impl KeptSettings {
    /// What the store holds, read; `None` when it holds none, or what it
    /// holds can't be read.
    pub(crate) async fn load(stored: &StoredSettings) -> Option<Self> {
        let json = stored.read().await?;
        serde_json::from_slice(&json)
            .inspect_err(|error| tracing::warn!(%error, "the kept call settings aren't valid JSON"))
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
            camera: kept_camera(&settings.camera),
            share: Some(KeptShare::from(settings.share)),
            microphone_processing: Some(KeptProcessing::from(settings.microphone_processing)),
            volumes: settings
                .volumes
                .iter()
                .map(|(person, volume)| (person.clone(), volume.percent()))
                .collect(),
        }
    }
}

impl TryFrom<KeptSettings> for CallSettings {
    type Error = PercentOutOfRange;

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
            camera: camera_choice(kept.camera),
            share: kept.share.map_or_else(ShareQuality::default, ShareQuality::from),
            microphone_processing: kept
                .microphone_processing
                .map_or_else(MicrophoneProcessing::default, MicrophoneProcessing::from),
            volumes: PersonVolumes::default(),
        };
        for (person, percent) in kept.volumes {
            settings.volumes.set(&person, PersonVolume::try_from(percent)?);
        }
        Ok(settings)
    }
}

/// What is kept of how a screen share is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct KeptShare {
    /// The most rows of its picture; `None` for the content's own.
    rows: Option<u16>,
    /// The most frames a second.
    frames_a_second: u8,
    /// Whether the cursor is left out; `false` in what was kept before it
    /// could be.
    #[serde(default)]
    cursor_hidden: bool,
    /// Whether its sound is left out; `false` in what was kept before it
    /// could be.
    #[serde(default)]
    sound_off: bool,
}

impl From<ShareQuality> for KeptShare {
    /// What is kept of `quality`.
    fn from(quality: ShareQuality) -> Self {
        Self {
            rows: quality.resolution.rows(),
            frames_a_second: quality.frame_rate.frames_a_second(),
            cursor_hidden: quality.cursor == ShareCursor::Hidden,
            sound_off: quality.sound == ShareSound::Off,
        }
    }
}

impl From<KeptShare> for ShareQuality {
    /// The quality `kept` holds; a number no resolution or frame rate has
    /// gives the one a share starts with.
    fn from(kept: KeptShare) -> Self {
        Self {
            resolution: ShareResolution::from_rows(kept.rows).unwrap_or_default(),
            frame_rate: ShareFrameRate::from_frames_a_second(kept.frames_a_second).unwrap_or_default(),
            cursor: if kept.cursor_hidden {
                ShareCursor::Hidden
            } else {
                ShareCursor::Shown
            },
            sound: if kept.sound_off {
                ShareSound::Off
            } else {
                ShareSound::Sent
            },
        }
    }
}

/// What is kept of the microphone's processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "as `MicrophoneProcessing` is")]
struct KeptProcessing {
    /// Whether any process is used.
    on: bool,
    /// Whether echo is cancelled.
    echo_cancellation: bool,
    /// Whether rumble is cut.
    high_pass: bool,
    /// Whether noise is taken out.
    noise_suppression: bool,
    /// Whether the voice is levelled.
    gain_control: bool,
}

impl From<MicrophoneProcessing> for KeptProcessing {
    /// What is kept of `processing`.
    fn from(processing: MicrophoneProcessing) -> Self {
        let MicrophoneProcessing {
            on,
            echo_cancellation,
            high_pass,
            noise_suppression,
            gain_control,
        } = processing;
        Self {
            on,
            echo_cancellation,
            high_pass,
            noise_suppression,
            gain_control,
        }
    }
}

impl From<KeptProcessing> for MicrophoneProcessing {
    /// The processing `kept` holds.
    fn from(kept: KeptProcessing) -> Self {
        let KeptProcessing {
            on,
            echo_cancellation,
            high_pass,
            noise_suppression,
            gain_control,
        } = kept;
        Self {
            on,
            echo_cancellation,
            high_pass,
            noise_suppression,
            gain_control,
        }
    }
}

/// The name kept for `choice`; `None` for the system's default.
fn kept_camera(choice: &CameraChoice) -> Option<String> {
    match choice {
        CameraChoice::SystemDefault => None,
        CameraChoice::Camera(id) => Some(id.as_str().to_owned()),
    }
}

/// The choice a kept `name` stands for.
fn camera_choice(name: Option<String>) -> CameraChoice {
    name.map_or(CameraChoice::SystemDefault, |name| {
        CameraChoice::Camera(CameraId::from(name))
    })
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
        assert_eq!(settings.input, DeviceChoice::Device(DeviceName::from("Headset")));
        assert_eq!(settings.output, DeviceChoice::SystemDefault);
        let myra = UserId::try_from("@myra:example.org").unwrap();
        assert_eq!(settings.volume_of(&myra).percent(), 150);
    }

    #[test]
    fn settings_kept_before_shares_load_with_the_share_a_first_one_has() {
        let kept_before_shares = r#"{
            "microphone_volume": 100,
            "playback_volume": 100,
            "input": null,
            "output": null,
            "volumes": []
        }"#;

        let kept: KeptSettings = serde_json::from_str(kept_before_shares).unwrap();
        let settings = CallSettings::try_from(kept).unwrap();

        assert_eq!(
            settings.share,
            ShareQuality {
                resolution: ShareResolution::P1080,
                frame_rate: ShareFrameRate::Fps30,
                cursor: ShareCursor::Shown,
                sound: ShareSound::Sent,
            }
        );
    }

    #[test]
    fn a_hidden_share_cursor_is_kept() {
        let chosen = CallSettings {
            share: ShareQuality {
                cursor: ShareCursor::Hidden,
                ..ShareQuality::default()
            },
            ..CallSettings::default()
        };

        let json = serde_json::to_vec(&KeptSettings::from(&chosen)).unwrap();
        let kept: KeptSettings = serde_json::from_slice(&json).unwrap();

        assert_eq!(CallSettings::try_from(kept).unwrap(), chosen);
    }

    #[test]
    fn a_share_kept_before_the_cursor_could_be_hidden_shows_it() {
        let kept_before_cursor = r#"{
            "microphone_volume": 100,
            "playback_volume": 100,
            "input": null,
            "output": null,
            "share": { "rows": 1440, "frames_a_second": 60 },
            "volumes": []
        }"#;

        let kept: KeptSettings = serde_json::from_str(kept_before_cursor).unwrap();
        let settings = CallSettings::try_from(kept).unwrap();

        assert_eq!(settings.share.cursor, ShareCursor::Shown);
        assert_eq!(settings.share.resolution, ShareResolution::P1440);
    }

    #[test]
    fn share_sound_turned_off_is_kept() {
        let chosen = CallSettings {
            share: ShareQuality {
                sound: ShareSound::Off,
                ..ShareQuality::default()
            },
            ..CallSettings::default()
        };

        let json = serde_json::to_vec(&KeptSettings::from(&chosen)).unwrap();
        let kept: KeptSettings = serde_json::from_slice(&json).unwrap();

        assert_eq!(CallSettings::try_from(kept).unwrap(), chosen);
    }

    #[test]
    fn a_share_kept_before_its_sound_could_be_turned_off_sends_it() {
        let kept_before_sound = r#"{
            "microphone_volume": 100,
            "playback_volume": 100,
            "input": null,
            "output": null,
            "share": { "rows": 1440, "frames_a_second": 60, "cursor_hidden": true },
            "volumes": []
        }"#;

        let kept: KeptSettings = serde_json::from_str(kept_before_sound).unwrap();
        let settings = CallSettings::try_from(kept).unwrap();

        assert_eq!(settings.share.sound, ShareSound::Sent);
        assert_eq!(settings.share.cursor, ShareCursor::Hidden);
    }

    #[test]
    fn a_chosen_share_resolution_and_frame_rate_are_kept() {
        let chosen = CallSettings {
            share: ShareQuality {
                resolution: ShareResolution::Source,
                frame_rate: ShareFrameRate::Fps60,
                cursor: ShareCursor::Shown,
                sound: ShareSound::Sent,
            },
            ..CallSettings::default()
        };

        let json = serde_json::to_vec(&KeptSettings::from(&chosen)).unwrap();
        let kept: KeptSettings = serde_json::from_slice(&json).unwrap();

        assert_eq!(CallSettings::try_from(kept).unwrap(), chosen);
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

    #[test]
    fn settings_kept_before_microphone_processing_load_with_every_process_on() {
        let kept_before_processing = r#"{
            "microphone_volume": 100,
            "playback_volume": 100,
            "input": null,
            "output": null,
            "volumes": []
        }"#;

        let kept: KeptSettings = serde_json::from_str(kept_before_processing).unwrap();
        let settings = CallSettings::try_from(kept).unwrap();

        assert_eq!(settings.microphone_processing, MicrophoneProcessing::default());
    }
}
