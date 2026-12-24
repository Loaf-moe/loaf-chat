//! Who on a connection is speaking and who is muted, and the scales
//! `WebRTC` takes volumes in.

use loaf_core::calls::{Level, PlayedVolume, Volume};
use loaf_core::ports::media_engine::MediaVoice;

/// What `LiveKit` says of one participant's sound.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Participant {
    /// The participant's identity.
    pub identity: String,
    /// Whether `LiveKit` counts them as speaking.
    pub is_speaking: bool,
    /// How loud they are, 0 to 1.
    pub audio_level: f32,
    /// Whether their microphone track is muted; `None` when they publish
    /// none.
    pub microphone_muted: Option<bool>,
}

impl From<Participant> for MediaVoice {
    /// How `participant` sounds, as the core names it: someone with no
    /// microphone published sends nothing, as someone muted does.
    fn from(participant: Participant) -> Self {
        Self {
            identity: participant.identity,
            speaking: participant.is_speaking.then(|| level(participant.audio_level)),
            muted: participant.microphone_muted.unwrap_or(true),
        }
    }
}

/// `LiveKit`'s audio level, 0 to 1, as a level from 0 to 100, rounded down.
/// Anything outside that range is held inside it.
#[expect(
    clippy::float_arithmetic,
    reason = "LiveKit gives the level as a float, and no cast is used to leave it"
)]
pub(super) fn level(audio_level: f32) -> Level {
    let scaled = audio_level * f32::from(Level::TOP);
    (0..=Level::TOP)
        .rev()
        .find(|&percent| f32::from(percent) <= scaled)
        .and_then(|percent| Level::try_from(percent).ok())
        .unwrap_or_default()
}

/// `volume` on the scale `WebRTC` plays a track at: 1 is as sent.
#[expect(clippy::float_arithmetic, reason = "WebRTC takes a track's volume as a float")]
pub(super) fn track_volume(volume: PlayedVolume) -> f64 {
    f64::from(volume.percent()) / 100.0
}

/// `volume` as the gain `WebRTC` applies to the captured microphone: 1 is
/// unchanged.
#[expect(clippy::float_arithmetic, reason = "WebRTC takes the capture gain as a float")]
pub(super) fn capture_gain(volume: Volume) -> f32 {
    f32::from(volume.percent()) / 100.0
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{PersonVolume, Volume};

    use super::*;

    /// What `person` percent is played at with playback at full.
    fn played(person: u8) -> PlayedVolume {
        Volume::default().played_with(PersonVolume::try_from(person).unwrap())
    }

    #[test]
    fn a_played_volume_is_webrtcs_scale() {
        assert_eq!(track_volume(played(0)), 0.0_f64);
        assert_eq!(track_volume(played(100)), 1.0_f64);
        assert_eq!(track_volume(played(200)), 2.0_f64);
        assert_eq!(track_volume(played(50)), 0.5_f64);
    }

    #[test]
    fn a_microphone_volume_is_the_gain() {
        assert_eq!(capture_gain(Volume::try_from(0).unwrap()), 0.0_f32);
        assert_eq!(capture_gain(Volume::try_from(50).unwrap()), 0.5_f32);
        assert_eq!(capture_gain(Volume::default()), 1.0_f32);
    }

    #[test]
    fn livekit_speakers_and_mutes_become_voices() {
        let speaking = Participant {
            identity: "@a:x:A".to_owned(),
            is_speaking: true,
            audio_level: 0.42,
            microphone_muted: Some(false),
        };
        let muted = Participant {
            identity: "@b:x:B".to_owned(),
            is_speaking: false,
            audio_level: 0.3,
            microphone_muted: Some(true),
        };
        let silent = Participant {
            identity: "@c:x:C".to_owned(),
            is_speaking: false,
            audio_level: 0.0,
            microphone_muted: None,
        };

        assert_eq!(
            MediaVoice::from(speaking),
            MediaVoice {
                identity: "@a:x:A".to_owned(),
                speaking: Some(Level::try_from(42).unwrap()),
                muted: false
            }
        );
        assert_eq!(
            MediaVoice::from(muted),
            MediaVoice {
                identity: "@b:x:B".to_owned(),
                speaking: None,
                muted: true
            }
        );
        // No microphone published sends nothing, as a muted one does.
        assert!(MediaVoice::from(silent).muted);
    }

    #[test]
    fn a_level_outside_livekits_range_is_held_inside_it() {
        assert_eq!(level(1.7).percent(), 100);
        assert_eq!(level(-0.2).percent(), 0);
        assert_eq!(level(f32::NAN).percent(), 0);
    }
}
