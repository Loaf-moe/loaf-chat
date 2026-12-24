//! What carries a call's media, and why it couldn't.

use async_trait::async_trait;

use crate::calls::{AudioDevices, AudioDirection, DeviceChoice, Level, PlayedVolume, Volume};

/// Carries a call's media: connects to a call backend and plays what the
/// people on it send.
#[async_trait]
pub trait MediaEngine: Send + Sync {
    /// Connects to the backend at `url` with `token`, subscribes to
    /// everyone's audio and plays it, decrypting it as `encryption` says.
    /// Resolves once connected, after the engine's own tries. Dropping the
    /// future before it resolves gives the connection up and leaves nothing
    /// connected: that is how a join is abandoned.
    ///
    /// # Errors
    ///
    /// [`MediaError::Unreachable`] when the backend can't be reached;
    /// [`MediaError::NoAudioOutput`] when this machine has no audio output
    /// or it can't be opened;
    /// [`MediaError::Other`] for anything else the engine reports.
    async fn connect(&self, url: &str, token: &str, encrypted: bool) -> Result<Box<dyn MediaConnection>, MediaError>;

    /// The machine's inputs and outputs as they are now, the system's
    /// default of each first.
    ///
    /// # Errors
    ///
    /// [`MediaError::Other`] when the machine's audio can't be read.
    fn audio_devices(&self) -> Result<AudioDevices, MediaError>;

    /// Captures from `choice` from here on, in a call under way too.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioInput`] when it can't be captured from.
    fn choose_input(&self, choice: &DeviceChoice) -> Result<(), MediaError>;

    /// Plays on `choice` from here on, in a call under way too.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioOutput`] when it can't be played on.
    fn choose_output(&self, choice: &DeviceChoice) -> Result<(), MediaError>;

    /// Sends the microphone at `volume` from here on.
    fn set_microphone_volume(&self, volume: Volume);
}

/// A connection to one call backend.
#[async_trait]
pub trait MediaConnection: Send + Sync {
    /// Sets the key the participant `identity` encrypts its frames with,
    /// at `index` of its key ring.
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>);
    /// Starts publishing this device's microphone on the connection, muted
    /// or live. Where the operating system has yet to be asked for the
    /// microphone, it is asked first. How it went comes as
    /// [`MediaEvent::MicrophoneSent`] or [`MediaEvent::MicrophoneNotSent`],
    /// however long the answer takes; a microphone that is published
    /// already is sent from the chosen input and reported the same way.
    fn publish_microphone(&mut self, muted: bool);
    /// Stops or resumes sending the published microphone; capture goes on.
    fn set_muted(&self, muted: bool);
    /// Plays the participant `identity` at `volume` from here on, also
    /// when they aren't on the connection yet.
    fn set_volume(&self, identity: &str, volume: PlayedVolume);
    /// What happens to the connection next; `None` once it has ended. No
    /// event is lost when the future is dropped before it resolves.
    async fn next_event(&mut self) -> Option<MediaEvent>;
    /// Stops playing the backend's audio at once, then leaves the backend,
    /// which can take any length of time.
    async fn disconnect(self: Box<Self>);
}

/// Something that happened to a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEvent {
    /// The connection dropped and the engine is connecting again.
    Reconnecting,
    /// The connection is back.
    Reconnected,
    /// The connection is over.
    Ended(MediaEnd),
    /// This device's microphone is published.
    MicrophoneSent,
    /// This device's microphone couldn't be published:
    /// [`MediaError::MicrophoneRefused`] when the operating system refuses
    /// the microphone, [`MediaError::NoAudioInput`] when the machine has no
    /// input or it can't be opened, [`MediaError::Other`] when the backend
    /// refuses the track.
    MicrophoneNotSent(MediaError),
    /// Who on the connection is speaking and who is muted, this device
    /// included: everyone it carries, whole, each time one changes.
    Voices(Vec<MediaVoice>),
    /// The device in use went away and another took over.
    DeviceFellBack {
        /// Whether it captured or played.
        direction: AudioDirection,
        /// The name of the device that went away.
        gone: String,
        /// The name of the device in use now.
        now: String,
    },
    /// The machine's audio inputs changed.
    InputsChanged,
}

/// How one participant on a connection sounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaVoice {
    /// The participant's identity on the backend.
    pub identity: String,
    /// How loud they are speaking; `None` while they aren't.
    pub speaking: Option<Level>,
    /// Whether their microphone is muted or not published.
    pub muted: bool,
}

/// Why a connection ended by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEnd {
    /// The engine gave up reconnecting.
    Unreachable,
    /// The backend removed this device.
    Removed,
    /// The backend closed the call.
    Closed,
    /// This device joined the same call a second time, and the backend
    /// keeps the newer connection.
    JoinedElsewhere,
    /// Anything else.
    Other {
        /// The engine's own words.
        message: String,
    },
}

/// Why a connection couldn't be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    /// The backend gave no answer.
    #[error("can't reach the call backend")]
    Unreachable,
    /// This machine has no audio output, or it couldn't be opened.
    #[error("the audio output couldn't be opened: {message}")]
    NoAudioOutput { message: String },
    /// The operating system refused this app the microphone.
    #[error("the operating system refused access to the microphone")]
    MicrophoneRefused,
    /// This machine has no audio input, or it couldn't be opened.
    #[error("the audio input couldn't be opened: {message}")]
    NoAudioInput { message: String },
    /// Anything else, in the engine's own words.
    #[error("the call backend failed: {message}")]
    Other {
        /// The engine's own words.
        message: String,
    },
}
