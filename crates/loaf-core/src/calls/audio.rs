//! A call's audio: volumes, devices, and who is speaking.

use crate::session::UserId;

/// A percent past the top of what it was given for: a volume or a level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{percent}% is past {top}%")]
pub struct PercentOutOfRange {
    /// The percent given.
    pub percent: u8,
    /// The highest that is taken.
    pub top: u8,
}

/// `percent` when it is at most `top`.
fn within(percent: u8, top: u8) -> Result<u8, PercentOutOfRange> {
    if percent <= top {
        Ok(percent)
    } else {
        Err(PercentOutOfRange { percent, top })
    }
}

/// The microphone's or playback's volume, from silence to 100%.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Volume(u8);

impl Volume {
    /// The highest percent.
    pub const TOP: u8 = 100;

    /// The volume as a percent, 0 to 100.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }

    /// What someone whose own volume is `person` is played at when this is
    /// the playback volume: the one as a share of the other.
    #[must_use]
    pub fn played_with(self, person: PersonVolume) -> PlayedVolume {
        let product = u16::from(self.0).saturating_mul(u16::from(person.0));
        let percent = product.checked_div(u16::from(Self::TOP)).unwrap_or_default();
        PlayedVolume(u8::try_from(percent).unwrap_or(PersonVolume::TOP))
    }
}

impl Default for Volume {
    /// Full volume.
    fn default() -> Self {
        Self(Self::TOP)
    }
}

impl TryFrom<u8> for Volume {
    type Error = PercentOutOfRange;

    /// The volume `percent`, which is at most 100.
    fn try_from(percent: u8) -> Result<Self, Self::Error> {
        within(percent, Self::TOP).map(Self)
    }
}

/// How loud one person is heard, from silence to 200%; 100% is as sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PersonVolume(u8);

impl PersonVolume {
    /// The highest percent.
    pub const TOP: u8 = 200;
    /// The percent at which a person is heard as sent.
    pub const AS_SENT: u8 = 100;

    /// The volume as a percent, 0 to 200.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }
}

impl Default for PersonVolume {
    /// As sent.
    fn default() -> Self {
        Self(Self::AS_SENT)
    }
}

impl TryFrom<u8> for PersonVolume {
    type Error = PercentOutOfRange;

    /// The volume `percent`, which is at most 200.
    fn try_from(percent: u8) -> Result<Self, Self::Error> {
        within(percent, Self::TOP).map(Self)
    }
}

/// What one person is played at: the playback volume times their own, from
/// silence to 200% of how they are sent. Made by [`Volume::played_with`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlayedVolume(u8);

impl PlayedVolume {
    /// The volume as a percent, 0 to 200.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }
}

/// How loud someone is speaking, from 0 to 100.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Level(u8);

impl Level {
    /// The loudest level.
    pub const TOP: u8 = 100;

    /// The level, 0 to 100.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Level {
    type Error = PercentOutOfRange;

    /// The level `percent`, which is at most 100.
    fn try_from(percent: u8) -> Result<Self, Self::Error> {
        within(percent, Self::TOP).map(Self)
    }
}

/// What the machine calls one of its audio devices, which is also what a
/// person reads; it stays the same while the device comes and goes. A
/// device is told from the others by it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceName(String);

impl DeviceName {
    /// The name as the machine gives it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for DeviceName {
    /// The device the machine calls `name`.
    fn from(name: String) -> Self {
        Self(name)
    }
}

impl From<&str> for DeviceName {
    /// The device the machine calls `name`.
    fn from(name: &str) -> Self {
        Self(name.to_owned())
    }
}

/// The machine's audio devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioDevices {
    /// What can be captured from.
    pub inputs: Vec<DeviceName>,
    /// The input the system uses by default; `None` when the machine has
    /// no input.
    pub default_input: Option<DeviceName>,
    /// What can be played on.
    pub outputs: Vec<DeviceName>,
    /// The output the system uses by default; `None` when the machine has
    /// no output.
    pub default_output: Option<DeviceName>,
}

/// The machine's audio devices couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the machine's audio devices couldn't be read: {text}")]
pub struct AudioDevicesError {
    /// The media engine's own text.
    pub text: String,
}

impl AudioDevices {
    /// Whether `choice` can be captured from: the system default always,
    /// a device when the machine has it.
    #[must_use]
    pub fn has_input(&self, choice: &DeviceChoice) -> bool {
        has(&self.inputs, choice)
    }

    /// Whether `choice` can be played on: the system default always, a
    /// device when the machine has it.
    #[must_use]
    pub fn has_output(&self, choice: &DeviceChoice) -> bool {
        has(&self.outputs, choice)
    }
}

/// Whether `choice` is the system default or one of `devices`.
fn has(devices: &[DeviceName], choice: &DeviceChoice) -> bool {
    match choice {
        DeviceChoice::SystemDefault => true,
        DeviceChoice::Device(name) => devices.contains(name),
    }
}

/// Which device a call captures from or plays on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DeviceChoice {
    /// Whichever the system uses by default.
    #[default]
    SystemDefault,
    /// This one.
    Device(DeviceName),
}

impl DeviceChoice {
    /// The device chosen; `None` for the system's default.
    #[must_use]
    pub const fn device(&self) -> Option<&DeviceName> {
        match self {
            Self::SystemDefault => None,
            Self::Device(name) => Some(name),
        }
    }
}

impl From<Option<DeviceName>> for DeviceChoice {
    /// The choice of `device`, or of the system's default for none.
    fn from(device: Option<DeviceName>) -> Self {
        device.map_or(Self::SystemDefault, Self::Device)
    }
}

/// Whether audio is captured or played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioDirection {
    /// Captured: a microphone.
    Input,
    /// Played: speakers or headphones.
    Output,
}

/// How loud each person is heard: 100% unless it was set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PersonVolumes(Vec<(UserId, PersonVolume)>);

impl PersonVolumes {
    /// Everyone heard at 100%.
    #[must_use]
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    /// How loud `person` is heard.
    #[must_use]
    pub fn of(&self, person: &UserId) -> PersonVolume {
        self.0
            .iter()
            .find(|(user, _)| user == person)
            .map_or_else(PersonVolume::default, |&(_, volume)| volume)
    }

    /// Has `person` heard at `volume`.
    pub(crate) fn set(&mut self, person: &UserId, volume: PersonVolume) {
        self.0.retain(|(user, _)| user != person);
        // Someone heard as sent isn't held.
        if volume != PersonVolume::default() {
            self.0.push((person.clone(), volume));
        }
    }

    /// The people whose volume isn't 100%, in the order they were set.
    pub fn iter(&self) -> impl Iterator<Item = (&UserId, PersonVolume)> {
        self.0.iter().map(|(user, volume)| (user, *volume))
    }
}

impl FromIterator<(UserId, PersonVolume)> for PersonVolumes {
    /// The volumes the people of `iter` are heard at, the last given for
    /// each.
    fn from_iter<People>(iter: People) -> Self
    where
        People: IntoIterator<Item = (UserId, PersonVolume)>,
    {
        let mut volumes = Self::none();
        for (person, volume) in iter {
            volumes.set(&person, volume);
        }
        volumes
    }
}

/// How one person in the call sounds right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    /// Who.
    pub user: UserId,
    /// How loud they are speaking; `None` while they aren't.
    pub speaking: Option<Level>,
    /// Whether every one of their devices in the call is muted.
    pub muted: bool,
}

/// What the microphone's sound goes through before it is sent, each process
/// switched on or off on its own. A process is used only while processing
/// is on; with it off, the sound goes out as captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each process is a switch of its own, as the settings show them"
)]
pub struct MicrophoneProcessing {
    /// Whether any process is used.
    pub on: bool,
    /// Whether the call's own sound is taken out of the microphone.
    pub echo_cancellation: bool,
    /// Whether rumble below the voice is cut.
    pub high_pass: bool,
    /// Whether noise is taken out.
    pub noise_suppression: bool,
    /// Whether the voice is levelled to an even loudness.
    pub gain_control: bool,
}

impl Default for MicrophoneProcessing {
    /// Every process on.
    fn default() -> Self {
        Self {
            on: true,
            echo_cancellation: true,
            high_pass: true,
            noise_suppression: true,
            gain_control: true,
        }
    }
}

impl MicrophoneProcessing {
    /// Whether the call's own sound is taken out of the microphone.
    #[must_use]
    pub const fn uses_echo_cancellation(&self) -> bool {
        self.on && self.echo_cancellation
    }

    /// Whether rumble below the voice is cut.
    #[must_use]
    pub const fn uses_high_pass(&self) -> bool {
        self.on && self.high_pass
    }

    /// Whether noise is taken out.
    #[must_use]
    pub const fn uses_noise_suppression(&self) -> bool {
        self.on && self.noise_suppression
    }

    /// Whether the voice is levelled to an even loudness.
    #[must_use]
    pub const fn uses_gain_control(&self) -> bool {
        self.on && self.gain_control
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_volume_past_its_top_is_refused() {
        assert_eq!(Volume::try_from(100).unwrap().percent(), 100);
        assert_eq!(Volume::try_from(101), Err(PercentOutOfRange { percent: 101, top: 100 }));
        assert_eq!(PersonVolume::try_from(200).unwrap().percent(), 200);
        assert_eq!(
            PersonVolume::try_from(201),
            Err(PercentOutOfRange { percent: 201, top: 200 })
        );
        assert_eq!(Level::try_from(101), Err(PercentOutOfRange { percent: 101, top: 100 }));
    }

    /// What someone at `person` percent is played at with playback at
    /// `playback` percent.
    fn played(playback: u8, person: u8) -> u8 {
        let playback = Volume::try_from(playback).unwrap();
        playback.played_with(PersonVolume::try_from(person).unwrap()).percent()
    }

    #[test]
    fn a_person_is_played_at_playback_times_their_own() {
        assert_eq!(played(50, 200), 100);
        assert_eq!(played(100, 200), 200);
        assert_eq!(played(0, 170), 0);
        assert_eq!(played(50, 50), 25);
        assert_eq!(played(100, 100), 100);
    }

    #[test]
    fn every_process_is_used_by_default() {
        let processing = MicrophoneProcessing::default();

        assert!(processing.uses_echo_cancellation());
        assert!(processing.uses_high_pass());
        assert!(processing.uses_noise_suppression());
        assert!(processing.uses_gain_control());
    }

    #[test]
    fn processing_switched_off_uses_no_process_whatever_each_says() {
        let processing = MicrophoneProcessing {
            on: false,
            ..MicrophoneProcessing::default()
        };

        assert!(!processing.uses_echo_cancellation());
        assert!(!processing.uses_high_pass());
        assert!(!processing.uses_noise_suppression());
        assert!(!processing.uses_gain_control());
    }

    #[test]
    fn a_process_switched_off_alone_is_the_only_one_unused() {
        let processing = MicrophoneProcessing {
            noise_suppression: false,
            ..MicrophoneProcessing::default()
        };

        assert!(processing.uses_echo_cancellation());
        assert!(processing.uses_high_pass());
        assert!(!processing.uses_noise_suppression());
        assert!(processing.uses_gain_control());
    }
}
