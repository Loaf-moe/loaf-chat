//! The account's call: joining a voice channel's call, its status, and
//! leaving it.

/// The account's call while it is signed in, and each call's task.
mod active;
/// A call's audio: volumes, devices, and who is speaking.
mod audio;
/// Call backends and which of them a call's people are on.
mod backends;
/// This device's camera in a call, and the machine's cameras.
mod camera;
/// A call's media connections, and who and what they carry.
mod connections;
/// The devices a call uses where they aren't the ones chosen.
mod devices;
/// Who a device in a call is to its backends.
mod identity;
/// The keys an encrypted call's senders encrypt with.
mod keys;
/// A call's link to one backend.
mod link;
/// This device's membership in a call, kept at the homeserver.
mod membership;
/// This device's media key: when it changes and who is sent it.
mod own_key;
/// Who in the call sends which picture.
mod pictures;
/// What the calls report as it happens.
mod reports;
/// When a call's leave is answered, and its delayed leave sent.
mod run;
/// Where `calls` talks to matrix-sdk's client and rooms.
mod sdk;
/// The call settings, observed and kept between runs.
mod settings;
/// This device's screen share in a call.
mod share;
/// The token exchange with a backend's token service.
mod token;
/// Who in the call is speaking and who is muted.
mod voices;

use alloc::sync::Arc;
use core::fmt;

use tokio::sync::watch;

pub(crate) use active::CallsService;
pub use audio::{
    AudioDevices, AudioDevicesError, AudioDirection, DeviceChoice, DeviceName, Level, MicrophoneProcessing,
    PercentOutOfRange, PersonVolume, PersonVolumes, PlayedVolume, Voice, Volume,
};
pub use camera::{
    Camera, CameraChoice, CameraError, CameraFailures, CameraId, CameraState, CameraStep, Cameras, NotSeen, SessionPart,
};
pub use devices::{DeviceSwitch, DeviceSwitches};
pub use pictures::{Picture, PictureId, PictureKind, PictureSender, Pictures};
pub use reports::Reports;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use sdk::{extend_call_membership, forget_encryption, keep_call_settings, restart_delayed_leave};
pub use settings::{CallSettings, CallSettingsChanges};
pub use share::{
    NotShared, ScreenSharing, ShareCursor, ShareError, ShareFailure, ShareFailures, ShareFrameRate, SharePhase,
    ShareQuality, ShareResolution, ShareShowing, ShareSound, ShareState, ShareStep, SharedContent, Unshareable,
};
pub use voices::Voices;

use crate::ports::media_engine::MediaEncryption;
use crate::rooms::RoomId;
use crate::session::{DeviceId, Ended, Session, UserId};

/// The signed-in account's call: the one it is in, and joining and
/// leaving. An account is in one call at a time. Once the account has been
/// signed out, [`Self::join`] and [`Self::leave`] do nothing.
#[derive(Clone)]
pub struct Calls {
    /// Holds the signed-in account's calls.
    session: Arc<Session>,
    /// Which sign-in this is.
    device: DeviceId,
}

impl Calls {
    /// The calls of the sign-in that made `device`.
    pub(crate) const fn new(session: Arc<Session>, device: DeviceId) -> Self {
        Self { session, device }
    }

    /// Leaves any call the account is in, then joins the call of the voice
    /// channel `room`. Returns at once; what happens next is reported by
    /// [`Self::status`]. Changes nothing when the account is in that call
    /// or joining it.
    pub fn join(&self, room: &RoomId) {
        if let Ok(rooms) = self.session.rooms_of(&self.device) {
            rooms.calls().join(room);
        }
    }

    /// Leaves the call the account is in or is joining; the status is
    /// [`CallStatus::None`] when this returns, whether or not the future is
    /// awaited. The future resolves once the homeserver has the leave or
    /// has refused it, or matrix-sdk has given up reaching it, for this
    /// call and any left just before it.
    pub fn leave(&self) -> impl Future<Output = ()> + Send + use<> {
        let left = self.session.rooms_of(&self.device).map(|rooms| rooms.calls().leave());
        async move {
            if let Ok(left) = left {
                left.await;
            }
        }
    }

    /// The call's status now and as it changes.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn status(&self) -> Result<CallStatuses, Ended> {
        Ok(self.session.rooms_of(&self.device)?.calls().statuses())
    }

    /// Mutes or unmutes this device's microphone, now and for the calls
    /// joined after, until the app quits.
    pub fn set_muted(&self, muted: bool) {
        self.tell_calls(|calls| calls.set_muted(muted));
    }

    /// Sets how loud the microphone is sent.
    pub fn set_microphone_volume(&self, volume: Volume) {
        self.tell_calls(|calls| calls.set_microphone_volume(volume));
    }

    /// Sets what the microphone's sound goes through before it is sent.
    pub fn set_microphone_processing(&self, processing: MicrophoneProcessing) {
        self.tell_calls(|calls| calls.set_microphone_processing(processing));
    }

    /// Sets how loud every call is heard.
    pub fn set_playback_volume(&self, volume: Volume) {
        self.tell_calls(|calls| calls.set_playback_volume(volume));
    }

    /// Sets how loud `person` is heard, in every call.
    pub fn set_volume_of(&self, person: &UserId, volume: PersonVolume) {
        self.tell_calls(|calls| calls.set_volume_of(person, volume));
    }

    /// Uses `choice` as the microphone, now and in later calls.
    pub fn choose_input(&self, choice: DeviceChoice) {
        self.tell_calls(|calls| calls.choose_input(choice));
    }

    /// Uses `choice` to play calls on, now and in later calls.
    pub fn choose_output(&self, choice: DeviceChoice) {
        self.tell_calls(|calls| calls.choose_output(choice));
    }

    /// Turns this device's camera on in the call the account is in or is
    /// joining; how it goes is in the call's [`Call::camera`].
    /// Nothing outside a call: each call starts with the
    /// camera off.
    pub fn turn_camera_on(&self) {
        self.tell_calls(CallsService::turn_camera_on);
    }

    /// Turns this device's camera off.
    pub fn turn_camera_off(&self) {
        self.tell_calls(CallsService::turn_camera_off);
    }

    /// Uses `choice` as the camera, now and in later calls.
    pub fn choose_camera(&self, choice: CameraChoice) {
        self.tell_calls(|calls| calls.choose_camera(choice));
    }

    /// The machine's cameras as they are now; none once the account has
    /// been signed out.
    #[must_use]
    pub fn cameras(&self) -> Cameras {
        self.session
            .rooms_of(&self.device)
            .map_or_else(|_ended| Cameras::default(), |rooms| rooms.calls().cameras())
    }

    /// Each time this device's camera couldn't be started or stopped
    /// being sent, with the reason, as it happens: a failure that repeats
    /// is reported each time.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn camera_failures(&self) -> Result<CameraFailures, Ended> {
        Ok(self.session.rooms_of(&self.device)?.calls().camera_failures())
    }

    /// Shares this device's screen in the call the account is in or is
    /// joining: the person is asked what to share. How it goes is in the
    /// call's [`Call::share`] and [`Self::share_failures`].
    pub fn share_screen(&self) {
        self.tell_calls(CallsService::share_screen);
    }

    /// Asks the person again what to share, the share going on.
    pub fn share_something_else(&self) {
        self.tell_calls(CallsService::share_something_else);
    }

    /// Stops sharing this device's screen.
    pub fn stop_sharing(&self) {
        self.tell_calls(CallsService::stop_sharing);
    }

    /// Pauses this device's screen share: nothing is captured or sent
    /// until it is resumed, and the others see its last picture. Does
    /// nothing while no share is sent.
    pub fn pause_share(&self) {
        self.tell_calls(CallsService::pause_share);
    }

    /// Resumes this device's paused screen share.
    pub fn resume_share(&self) {
        self.tell_calls(CallsService::resume_share);
    }

    /// Shares at `resolution`, now and in later shares.
    pub fn set_share_resolution(&self, resolution: ShareResolution) {
        self.tell_calls(|calls| calls.set_share_resolution(resolution));
    }

    /// Shares at `frame_rate`, now and in later shares.
    pub fn set_share_frame_rate(&self, frame_rate: ShareFrameRate) {
        self.tell_calls(|calls| calls.set_share_frame_rate(frame_rate));
    }

    /// Shares with the cursor `cursor`, now and in later shares.
    pub fn set_share_cursor(&self, cursor: ShareCursor) {
        self.tell_calls(|calls| calls.set_share_cursor(cursor));
    }

    /// Sends a share's sound or not, now and in later shares.
    pub fn set_share_sound(&self, sound: ShareSound) {
        self.tell_calls(|calls| calls.set_share_sound(sound));
    }

    /// Whether this machine's screen can be shared; it can't once the
    /// account has signed out.
    #[must_use]
    pub fn screen_sharing(&self) -> ScreenSharing {
        self.session
            .rooms_of(&self.device)
            .map_or(ScreenSharing::Unavailable(Unshareable::SignedOut), |rooms| {
                rooms.calls().screen_sharing()
            })
    }

    /// Each time this device's screen share couldn't be started or stopped
    /// being sent without the person ending it, in the account's calls,
    /// with the reason, as it happens.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn share_failures(&self) -> Result<ShareFailures, Ended> {
        Ok(self.session.rooms_of(&self.device)?.calls().share_failures())
    }

    /// Who in the account's call sends which picture, this device's
    /// included, now and as it changes.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn pictures(&self) -> Result<Pictures, Ended> {
        Ok(self.session.rooms_of(&self.device)?.calls().pictures())
    }

    /// Sets how loud `person`'s screen share is heard, until the call the
    /// account is in ends. Nothing outside a call.
    pub fn set_share_volume_of(&self, person: &UserId, volume: PersonVolume) {
        self.tell_calls(|calls| calls.set_share_volume_of(person, volume));
    }

    /// The machine's audio devices as they are now; none once the account
    /// has been signed out.
    ///
    /// # Errors
    ///
    /// The machine's audio couldn't be read.
    pub fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError> {
        self.session.rooms_of(&self.device).map_or_else(
            |_ended| Ok(AudioDevices::default()),
            |rooms| rooms.calls().audio_devices(),
        )
    }

    /// The call settings now and as they change.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn settings(&self) -> Result<CallSettingsChanges, Ended> {
        Ok(self.session.rooms_of(&self.device)?.calls().settings())
    }

    /// Each device that goes away while a call uses it, with the one that
    /// took over, and each chosen device that comes back and is in use
    /// again, as it happens. The choice stays for the next call.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn device_switches(&self) -> Result<DeviceSwitches, Ended> {
        Ok(self.session.rooms_of(&self.device)?.calls().device_switches())
    }

    /// Who in the account's call is speaking and who is muted, now and as
    /// it changes.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn voices(&self) -> Result<Voices, Ended> {
        Ok(self.session.rooms_of(&self.device)?.calls().voices())
    }

    /// Publishes the microphone again in a call where the operating system
    /// refused it or the machine had no input: the app calls this when
    /// either may have changed, as when its window becomes active again.
    pub fn retry_microphone(&self) {
        self.tell_calls(CallsService::retry_microphone);
    }

    /// Has the account's calls make `change`; nothing once the account has
    /// been signed out.
    fn tell_calls(&self, change: impl FnOnce(&CallsService)) {
        if let Ok(rooms) = self.session.rooms_of(&self.device) {
            change(rooms.calls());
        }
    }
}

// Shows the sign-in the calls belong to.
impl fmt::Debug for Calls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Calls")
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// The account's call status as it changes. A status replaced before it was
/// read is skipped.
#[derive(Debug)]
pub struct CallStatuses {
    /// The status, as the account's calls publish it.
    statuses: watch::Receiver<CallStatus>,
}

impl CallStatuses {
    /// The statuses `statuses` receives, the one it holds now first.
    pub(crate) fn new(mut statuses: watch::Receiver<CallStatus>) -> Self {
        statuses.mark_changed();
        Self { statuses }
    }

    /// The status now on the first call; each later call waits for a
    /// change. `None` once the account has been signed out.
    pub async fn next(&mut self) -> Option<CallStatus> {
        self.statuses.changed().await.ok()?;
        Some(self.statuses.borrow_and_update().clone())
    }
}

/// The call the account is in, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallStatus {
    /// The account is in no call.
    None,
    /// The account is joining or in a call.
    Active(Call),
    /// The last call ended by itself.
    Ended {
        /// The room whose call it was.
        room: RoomId,
        /// Why it ended.
        error: CallError,
        /// How far the account had come into the call.
        during: CallStage,
    },
}

/// How far into a call the account had come when it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallStage {
    /// It was still joining.
    Joining,
    /// It was in the call.
    Joined,
}

impl From<CallConnection> for CallStage {
    /// How far into a call one whose connection is `connection` is.
    fn from(connection: CallConnection) -> Self {
        match connection {
            CallConnection::Joining => Self::Joining,
            CallConnection::Connected | CallConnection::Reconnecting => Self::Joined,
        }
    }
}

/// A call the account is joining or in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// The voice channel's room.
    pub room: RoomId,
    /// How the call's media is encrypted: per sender when the room is.
    pub encryption: MediaEncryption,
    /// How far along the connection is.
    pub connection: CallConnection,
    /// Why people in the call aren't heard: an error for each backend that
    /// can't be connected now, and one for each membership that names no
    /// backend that reads. A backend being connected to for people it hasn't
    /// failed for isn't here until that fails.
    pub unheard: Vec<CallError>,
    /// Why this device isn't heard by someone, while the call goes on.
    pub unsent: Vec<NotHeard>,
    /// This device's camera.
    pub camera: CameraState,
    /// This device's screen share.
    pub share: ShareState,
    /// How loud each person's screen share is heard, as set in this call.
    pub share_volumes: PersonVolumes,
    /// Whether this device plays the call's sound.
    pub playback: Playback,
}

impl Call {
    /// The call of `room` as its join starts.
    pub(crate) const fn joining(room: RoomId, encryption: MediaEncryption) -> Self {
        Self {
            room,
            encryption,
            connection: CallConnection::Joining,
            unheard: Vec::new(),
            unsent: Vec::new(),
            camera: CameraState::Off { unseen: None },
            share: ShareState::Off { unshared: None },
            share_volumes: PersonVolumes::none(),
            playback: Playback::Playing,
        }
    }

    /// How loud `person`'s screen share is heard: 100% unless it was set
    /// in this call.
    #[must_use]
    pub fn share_volume_of(&self, person: &UserId) -> PersonVolume {
        self.share_volumes.of(person)
    }
}

/// Why this device isn't heard by someone in its call, while the call goes
/// on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotHeard {
    /// Its own backend can't be connected, for the reason held: nobody
    /// hears it. The backend is being tried again.
    #[error("the call's own backend can't be connected: {0}")]
    Backend(CallError),
    /// The operating system refused this app the microphone: nobody hears
    /// it.
    #[error("the operating system refused access to the microphone")]
    MicrophoneRefused,
    /// This machine has no audio input: nobody hears it.
    #[error("this machine has no audio input")]
    NoInputDevice,
    /// The audio input couldn't be opened: nobody hears it.
    #[error("the audio input couldn't be opened: {text}")]
    InputNotOpened {
        /// The media engine's own text.
        text: String,
    },
    /// The microphone dropped out: nobody hears it until the media engine
    /// has it back, which it keeps trying.
    #[error("the microphone dropped out")]
    MicrophoneInterrupted,
    /// The backend at `host` didn't take this device's microphone: nobody
    /// hears it.
    #[error("{host} didn't take the microphone: {text}")]
    MicrophoneNotSent {
        /// The host of the backend's `LiveKit` server.
        host: String,
        /// The media engine's own text.
        text: String,
    },
    /// This device's media key didn't reach `people`'s devices, who don't
    /// hear it until it does. Everyone else hears it.
    #[error("the call's key couldn't be sent to {}", people.iter().map(UserId::as_str).collect::<Vec<_>>().join(", "))]
    KeysNotSent {
        /// Whose devices didn't get the key.
        people: Vec<UserId>,
        /// Why the homeserver kept it from them, when it said; `None` when
        /// their devices have no keys to encrypt it for.
        cause: Option<CallError>,
    },
}

/// Whether this device plays the call's sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Playback {
    /// It plays everyone it connects to.
    Playing,
    /// It plays nobody while the media engine tries again; the call goes
    /// on.
    Lost,
}

/// How far along a call's connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallConnection {
    /// Not connected yet.
    Joining,
    /// Connected: the others are heard, but for those on a backend that is
    /// in [`Call::unheard`] or still being connected to.
    Connected,
    /// The connection dropped and is being made again.
    Reconnecting,
}

/// Why a call couldn't be joined, or ended. `service` and `host` are host
/// names, with any port.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// The homeserver advertises no `LiveKit` transport (MSC4143).
    #[error("{server} advertises no call backend (MSC4143)")]
    NoBackend {
        /// The homeserver's name.
        server: String,
    },
    /// The homeserver advertises `LiveKit` transports, and none of their
    /// URLs reads.
    #[error("{server} advertises a call backend whose URL doesn't read: {url}")]
    InvalidBackend {
        /// The homeserver's name.
        server: String,
        /// The first transport's URL, as advertised.
        url: String,
    },
    /// The token service answered with an error.
    #[error("{service} refused the call token: {text} ({code})")]
    TokenRefused {
        /// The token service's host.
        service: String,
        /// The Matrix `errcode`, or the HTTP status.
        code: String,
        /// The service's own text.
        text: String,
    },
    /// The token service took the request and answered with no token.
    #[error("{service} answered with no call token")]
    TokenUnreadable {
        /// The token service's host.
        service: String,
    },
    /// The homeserver refused this device's call membership, when joining
    /// or during the call.
    #[error("{server} refused the call membership: {text} ({code})")]
    MembershipRefused {
        /// The homeserver's name.
        server: String,
        /// The Matrix `errcode`, or the HTTP status.
        code: String,
        /// The homeserver's own text.
        text: String,
    },
    /// The backend removed this device from the call.
    #[error("{host} removed this device from the call")]
    Removed {
        /// The backend's host.
        host: String,
    },
    /// The backend closed the call.
    #[error("{host} closed the call")]
    CallClosed {
        /// The backend's host.
        host: String,
    },
    /// This device joined the call on the backend a second time, which
    /// ended the connection it had.
    #[error("this device joined the call on {host} a second time")]
    JoinedElsewhere {
        /// The backend's host.
        host: String,
    },
    /// The homeserver gave no answer.
    #[error("can't reach {server}")]
    HomeserverUnreachable {
        /// The homeserver's name.
        server: String,
    },
    /// The token service gave no answer.
    #[error("can't reach {service}")]
    TokenServiceUnreachable {
        /// The token service's host.
        service: String,
    },
    /// The backend gave no answer, or stopped answering.
    #[error("can't reach {host}")]
    BackendUnreachable {
        /// The backend's host.
        host: String,
    },
    /// The backend answered with an error, or its connection ended with
    /// one.
    #[error("the call on {host} failed: {text}")]
    BackendFailed {
        /// The backend's host.
        host: String,
        /// The media engine's own text.
        text: String,
    },
    /// The homeserver answered a request of the call with an error.
    #[error("{server} answered {code}: {text}")]
    HomeserverFailed {
        /// The homeserver's name.
        server: String,
        /// The Matrix `errcode`, or the HTTP status.
        code: String,
        /// The homeserver's own text.
        text: String,
    },
    /// Someone in the call isn't heard: their call membership names no
    /// `LiveKit` backend.
    #[error("the call membership of {} names no call backend", user.as_str())]
    PersonWithoutBackend {
        /// Whose membership it is.
        user: UserId,
    },
    /// Someone in the call isn't heard: the URL of the backend their call
    /// membership names doesn't read.
    #[error("the call membership of {} names a call backend whose URL doesn't read: {url}", user.as_str())]
    PersonWithInvalidBackend {
        /// Whose membership it is.
        user: UserId,
        /// The backend's URL, as the membership has it.
        url: String,
    },
    /// This machine has no audio output, or it couldn't be opened.
    #[error("the audio output couldn't be opened: {text}")]
    NoAudioOutput {
        /// The media engine's own text.
        text: String,
    },
    /// The room to join a call in is no voice channel the account has
    /// joined.
    #[error("not a voice channel the account is in")]
    NotAVoiceChannel,
    /// The account isn't in the call's room any more: it left, or was
    /// kicked or banned.
    #[error("no longer in the call's room")]
    LeftRoom,
    /// matrix-sdk failed on this device, as when its store can't be read.
    #[error("matrix-sdk failed: {text}")]
    Sdk {
        /// matrix-sdk's own text.
        text: String,
    },
}
