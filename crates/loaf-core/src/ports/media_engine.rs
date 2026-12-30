//! What carries a call's media, and why it couldn't.

use async_trait::async_trait;

use crate::calls::{
    AudioDevices, AudioDevicesError, AudioDirection, CameraChoice, CameraError, Cameras, DeviceChoice, Level,
    MicrophoneProcessing, PictureId, PictureKind, PlayedVolume, ScreenSharing, ShareError, ShareQuality, ShareShowing,
    Volume,
};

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
    async fn connect(
        &self,
        url: &str,
        token: &str,
        encryption: MediaEncryption,
    ) -> Result<Box<dyn MediaConnection>, MediaError>;

    /// The machine's inputs and outputs as they are now, the system's
    /// default of each first.
    ///
    /// # Errors
    ///
    /// The machine's audio can't be read.
    fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError>;

    /// Captures from `choice` from here on, in a call under way too.
    ///
    /// # Errors
    ///
    /// It can't be captured from.
    fn choose_input(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed>;

    /// Plays on `choice` from here on, in a call under way too.
    ///
    /// # Errors
    ///
    /// It can't be played on.
    fn choose_output(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed>;

    /// Sends the microphone at `volume` from here on.
    fn set_microphone_volume(&self, volume: Volume);

    /// Has the microphone's sound go through `processing` from here on. An
    /// engine whose processing can't be switched keeps its own.
    fn set_microphone_processing(&self, processing: MicrophoneProcessing);

    /// The machine's cameras as they are now.
    fn cameras(&self) -> Cameras;

    /// Captures from `choice` from here on, in a call under way too.
    fn choose_camera(&self, choice: &CameraChoice);

    /// Whether this machine's screen can be shared.
    fn screen_sharing(&self) -> ScreenSharing;

    /// Shares at `quality` from here on, in a share under way too.
    fn set_share_quality(&self, quality: ShareQuality);
}

/// How a call's media is encrypted between the people in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaEncryption {
    /// It isn't: the backends can hear the call.
    None,
    /// Each sender encrypts its frames with a key of its own, which
    /// [`MediaConnection::set_key`] sets.
    PerSender,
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
    /// however long the answer takes.
    fn publish_microphone(&mut self, muted: bool);
    /// Stops or resumes sending the published microphone; capture goes on.
    fn set_muted(&self, muted: bool);
    /// Plays the participant `identity` at `volume` from here on, also
    /// when they aren't on the connection yet.
    fn set_volume(&self, identity: &str, volume: PlayedVolume);
    /// Starts capturing this device's camera and sending it on the
    /// connection. Where the operating system has yet to be asked for the
    /// camera, it is asked first. How it went comes as
    /// [`MediaEvent::CameraSent`] or [`MediaEvent::CameraNotSent`], however
    /// long the answer takes. A start made while an earlier one is yet to
    /// be answered gets that one's answer and none of its own.
    fn start_camera(&mut self);
    /// Stops capturing this device's camera and sending it. A start that
    /// is yet to be answered may get no answer, or
    /// [`MediaEvent::CameraNotSent`].
    fn stop_camera(&mut self);
    /// Asks the person what to share, then captures it with its sound and
    /// sends both on the connection. How it went comes as
    /// [`MediaEvent::ShareSent`], [`MediaEvent::ShareNotSent`] or
    /// [`MediaEvent::ShareEnded`], however long the person takes.
    fn start_share(&mut self);
    /// Asks the person again what to share, the share going on.
    fn pick_share_again(&mut self);
    /// Stops capturing this device's share and sending it.
    fn stop_share(&mut self);
    /// Pauses or resumes the share that is sent: while paused, nothing of
    /// it is captured, encoded or sent. Does nothing while none is sent.
    fn set_share_paused(&mut self, paused: bool);
    /// Plays the sound of the participant `identity`'s screen share at
    /// `volume` from here on, also when they aren't sharing yet.
    fn set_share_volume(&self, identity: &str, volume: PlayedVolume);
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
    /// This device's microphone couldn't be published.
    MicrophoneNotSent(MicrophoneError),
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
    /// The chosen device went away earlier, or was missing when the
    /// connection opened, and is in use again.
    DeviceReturned {
        /// Whether it captures or plays.
        direction: AudioDirection,
        /// Its name.
        device: String,
    },
    /// The machine's audio inputs changed.
    InputsChanged,
    /// This device's microphone dropped out; the engine keeps trying to
    /// capture it, logs why, and reports `MicrophoneSent` once it's back.
    MicrophoneInterrupted,
    /// This device can't play the connection's sound; the engine keeps
    /// trying to, and logs why.
    PlaybackLost,
    /// This device plays the connection's sound again.
    PlaybackBack,
    /// This device's camera is captured and sent.
    CameraSent,
    /// This device's camera isn't sent, or stopped being sent.
    CameraNotSent(CameraUnsent),
    /// The pictures the connection carries, this device's included: all of
    /// them, whole, each time one changes.
    Pictures(Vec<MediaPicture>),
    /// This device's screen share is captured and sent.
    ShareSent,
    /// This device's screen share isn't sent, or stopped being sent.
    ShareNotSent(ShareUnsent),
    /// The person ended this device's screen share outside the app, or
    /// picked nothing to share.
    ShareEnded,
    /// What this device's screen share shows, sent each time that changes,
    /// before or after `ShareSent`.
    ShareShowing(ShareShowing),
}

/// A picture one participant on a connection sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPicture {
    /// The participant's identity on the backend.
    pub identity: String,
    /// What it shows.
    pub kind: PictureKind,
    /// Names the picture to whatever draws it.
    pub id: PictureId,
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
    NoAudioOutput {
        /// The engine's own words.
        message: String,
    },
    /// Anything else.
    #[error("the call backend failed: {message}")]
    Other {
        /// The engine's own words.
        message: String,
    },
}

/// Why this device's microphone couldn't be published.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MicrophoneError {
    /// The operating system refused this app the microphone.
    #[error("the operating system refused access to the microphone")]
    Refused,
    /// This machine has no audio input.
    #[error("this machine has no audio input")]
    NoInputDevice,
    /// The audio input couldn't be opened, in the engine's own words.
    #[error("the audio input couldn't be opened: {message}")]
    InputNotOpened { message: String },
    /// The backend didn't take the track, in the engine's own words.
    #[error("the call backend didn't take the microphone: {message}")]
    NotTaken { message: String },
}

/// A chosen audio device couldn't be captured from or played on, in the
/// engine's own words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the audio device couldn't be used: {message}")]
pub struct DeviceNotUsed {
    /// The engine's own text.
    pub message: String,
}

/// Why this device's camera isn't sent on a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraUnsent {
    /// The camera isn't captured.
    Camera(CameraError),
    /// The backend gave no answer when it was sent the camera's track.
    Unreachable,
    /// The backend didn't take the camera's track.
    NotTaken {
        /// The engine's own text.
        message: String,
    },
    /// The backend has no camera's track after the connection came back.
    NotSentAgain,
}

impl From<CameraError> for CameraUnsent {
    /// A camera that isn't captured isn't sent.
    fn from(error: CameraError) -> Self {
        Self::Camera(error)
    }
}

/// Why this device's screen share isn't sent on a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareUnsent {
    /// The screen isn't captured.
    Share(ShareError),
    /// The backend gave no answer when it was sent the share's tracks.
    Unreachable,
    /// The backend didn't take one of the share's tracks.
    NotTaken {
        /// The engine's own text.
        message: String,
    },
    /// The backend has no share's tracks after the connection came back.
    NotSentAgain,
}

impl From<ShareError> for ShareUnsent {
    /// A screen that isn't captured isn't sent.
    fn from(error: ShareError) -> Self {
        Self::Share(error)
    }
}
