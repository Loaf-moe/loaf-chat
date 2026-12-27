//! A call's media over `LiveKit`: connects to an SFU, plays what its
//! participants send through `WebRTC`'s own audio device, and decrypts with
//! the keys the core hands over.

/// What the microphone's sound goes through before it is sent.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
mod audio_pipeline;
/// This device's camera on a connection.
mod camera;
/// The thread that encodes the camera's pictures.
mod camera_encoder;
/// The machine's audio devices and which a call uses.
mod devices;
/// The thread that decodes one received picture's frames.
mod picture_decoder;
/// The pictures a connection carries, and their frames.
mod pictures;
/// The call's audio through `PipeWire`.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
mod pipewire;
/// The call's sound as Loaf plays it.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
mod playback;
/// This device's screen share on a connection.
mod share;
/// Who is speaking and muted, and `WebRTC`'s volume scales.
mod voices;

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::future::poll_fn;
use core::mem;
use core::pin::pin;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use core::sync::atomic::{AtomicU64, Ordering};
use core::task::Poll;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
use livekit::PlatformAudio;
use livekit::e2ee::key_provider::{KeyProvider, KeyProviderOptions};
use livekit::e2ee::manager::E2eeManager;
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::id::ParticipantIdentity;
use livekit::options::TrackPublishOptions;
use livekit::participant::LocalParticipant;
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
use livekit::participant::RemoteParticipant;
use livekit::rtc_engine::EngineError;
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::track::{LocalAudioTrack, LocalTrack, RemoteTrack, TrackKind, TrackSource};
use livekit::webrtc::native::frame_cryptor::KeyDerivationAlgorithm;
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use livekit::{DisconnectReason, Room, RoomError, RoomEvent, RoomOptions};
use livekit_signaling::SignalError;
use loaf_core::calls::{
    AudioDevices, AudioDevicesError, AudioDirection, CameraChoice, CameraError, Cameras, DeviceChoice, DeviceName,
    PlayedVolume, ScreenSharing, ShareQuality, Volume,
};
use loaf_core::ports::media_engine::{
    CameraUnsent, DeviceNotUsed, MediaConnection, MediaEncryption, MediaEnd, MediaEngine, MediaError, MediaEvent,
    MediaVoice, MicrophoneError, ShareUnsent,
};
use rustls::crypto::aws_lc_rs;
use sync_wrapper::SyncWrapper;
use tokio::sync::mpsc::UnboundedReceiver;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::watch;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use tokio::task::JoinHandle;

use self::camera::{Camera, CameraStart, CameraTrack, begin_camera};
use self::devices::InUse;
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
use self::devices::{DeviceChange, Listed};
pub use self::picture_decoder::Wanted;
use self::pictures::ConnectionPictures;
pub use self::pictures::{PictureFrames, PictureSubscription};
use self::share::{ShareOver, ShareStart, ShareSwitch, StartedShare, start_share};
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use livekit::webrtc::audio_frame::AudioFrame;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use livekit::webrtc::audio_source::native::NativeAudioSource;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};

#[cfg(all(target_os = "linux", feature = "pipewire"))]
use self::audio_pipeline::{Cleaner, FRAME_SAMPLES, Framer, SAMPLE_RATE};
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use self::pipewire::{PipeWireError, StreamThread};
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use self::playback::{ConnectionId, Mix, Reader, TrackKey, supervise};
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
use self::voices::track_volume;
use self::voices::{Participant, capture_gain};
use super::camera::list as list_cameras;
use super::device_access::{Access, GuardedDevice};
use super::screen_capture::SCREEN_SHARING;
use crate::messages;

/// How many of a sender's ratcheted keys are tried for a frame; Element
/// Call's value, which every sender in a call assumes.
const RATCHET_WINDOW: i32 = 10;

/// How many keys a sender's ring holds: every index a media key can have.
const KEY_RING_SIZE: i32 = 256;

/// The name `LiveKit` knows the microphone's track by.
const MICROPHONE_TRACK: &str = "microphone";

/// The media engine over `LiveKit`'s Rust SDK.
#[derive(Default)]
pub struct LiveKitEngine {
    /// The audio its connections share.
    audio: Arc<EngineAudio>,
    /// The camera that was chosen.
    camera: watch::Sender<CameraChoice>,
    /// How a share is sent.
    share_quality: watch::Sender<ShareQuality>,
    /// The frames of its connections' pictures.
    pictures: PictureFrames,
}

/// The audio every connection shares: what was chosen, and what is in use
/// while a connection is open.
#[derive(Default)]
struct EngineAudio {
    /// What was chosen and what is in use.
    state: Mutex<AudioState>,
    /// Marked as changed each time the machine's devices change.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    devices_changed: watch::Sender<()>,
    /// Marked as changed each time another input is chosen while one is
    /// captured from.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    input_chosen: watch::Sender<()>,
    /// Marked as changed each time another output is chosen while the call
    /// is played.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    output_chosen: watch::Sender<()>,
    /// Every connection's sound, as it is played.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    mix: Arc<Mutex<Mix>>,
    /// Why the call's sound isn't played; `None` while it is.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    playback: watch::Sender<Option<String>>,
    /// The number the next connection is told apart by.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    next_connection: AtomicU64,
    /// Held while `WebRTC` is told who watches the machine's devices, which
    /// it takes from one caller at a time.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    watching: Mutex<()>,
}

/// What was chosen for a call's audio, and what is in use.
#[derive(Default)]
struct AudioState {
    /// What to capture from.
    input: DeviceChoice,
    /// What to play on.
    output: DeviceChoice,
    /// How loud the microphone is sent.
    microphone_volume: Volume,
    /// What is captured from; `None` while nothing is.
    input_in_use: Option<InUse>,
    /// What is played on; `None` while no connection is open.
    output_in_use: Option<InUse>,
    /// How many connections are open.
    open: usize,
    /// Keeps the call's sound played while a connection is open.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    playing: Option<JoinHandle<()>>,
}

impl AudioState {
    /// What is in use for `direction`.
    const fn in_use(&mut self, direction: AudioDirection) -> &mut Option<InUse> {
        match direction {
            AudioDirection::Input => &mut self.input_in_use,
            AudioDirection::Output => &mut self.output_in_use,
        }
    }

    /// What was chosen for `direction`.
    const fn choice(&self, direction: AudioDirection) -> &DeviceChoice {
        match direction {
            AudioDirection::Input => &self.input,
            AudioDirection::Output => &self.output,
        }
    }
}

/// A connection counted as open until this is dropped.
struct OpenConnection(Arc<EngineAudio>);

impl Drop for OpenConnection {
    /// With the last connection closed, the call's sound isn't played and
    /// nothing is in use.
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.open = state.open.saturating_sub(1);
        if state.open == 0 {
            state.input_in_use = None;
            state.output_in_use = None;
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            if let Some(playing) = state.playing.take() {
                playing.abort();
            }
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            self.0.playback.send_replace(None);
        }
    }
}

/// Why a device of the machine can't be captured from or played on.
enum DeviceUnusable {
    /// The machine has none for that direction.
    NoDevice,
    /// `WebRTC` couldn't switch to it, in its own words.
    NotSwitched {
        /// `WebRTC`'s own text.
        message: String,
    },
}

impl DeviceUnusable {
    /// Why, in words, for a device that captures or plays as `direction`
    /// says.
    fn into_message(self, direction: AudioDirection) -> String {
        match self {
            Self::NoDevice => messages::no_device_found(direction).to_owned(),
            Self::NotSwitched { message } => message,
        }
    }
}

impl From<DeviceUnusable> for MicrophoneError {
    /// Why the microphone isn't published, when its input is what can't be
    /// used.
    fn from(unusable: DeviceUnusable) -> Self {
        match unusable {
            DeviceUnusable::NoDevice => Self::NoInputDevice,
            DeviceUnusable::NotSwitched { message } => Self::InputNotOpened { message },
        }
    }
}

impl EngineAudio {
    /// What was chosen and what is in use. A poisoned lock only means a
    /// panic elsewhere; each value is assigned whole.
    fn state(&self) -> MutexGuard<'_, AudioState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a connection is open, and so `WebRTC`'s audio device on.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn is_open(&self) -> bool {
        self.state().open > 0
    }

    /// Counts one more connection as open, until what it returns is
    /// dropped. A connection is counted before it takes a device into use:
    /// the last one closing then leaves that device in use.
    fn count_open(self: &Arc<Self>) -> OpenConnection {
        let mut state = self.state();
        state.open = state.open.saturating_add(1);
        OpenConnection(Arc::clone(self))
    }

    /// Holds `device` as what `direction` uses, while a connection is open.
    fn set_in_use(&self, direction: AudioDirection, device: InUse) {
        let mut state = self.state();
        if state.open > 0 {
            *state.in_use(direction) = Some(device);
        }
    }

    /// Captures from or plays on what was chosen for `direction`, or the
    /// system's default when the machine doesn't have it. The machine is
    /// asked with nothing locked, since it can take a while to answer.
    ///
    /// # Errors
    ///
    /// The machine has no such device, or `WebRTC` couldn't switch to it.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn use_chosen(&self, audio: &PlatformAudio, direction: AudioDirection) -> Result<(), DeviceUnusable> {
        let choice = self.state().choice(direction).clone();
        let list = list_devices(audio, direction);
        let selected = list.select(&choice).ok_or(DeviceUnusable::NoDevice)?;
        switch_device(audio, direction, selected.index)?;
        self.set_in_use(direction, selected.in_use);
        Ok(())
    }

    /// The `PipeWire` node to capture from or play on for what was chosen
    /// for `direction`, or `None` to follow the system's default, which is
    /// then in use. The machine is asked with nothing locked.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached, or has no device of `direction`.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn chosen_device(&self, direction: AudioDirection) -> Result<Option<String>, DeviceUnusable> {
        let choice = self.state().choice(direction).clone();
        let devices = pipewire::devices(direction).map_err(|error| DeviceUnusable::NotSwitched {
            message: error.to_string(),
        })?;
        let selected = devices.list().select(&choice).ok_or(DeviceUnusable::NoDevice)?;
        let target = devices.target(selected.index);
        self.set_in_use(direction, selected.in_use);
        Ok(target)
    }

    /// Plays every connection's sound on the output that was chosen, from
    /// now until the last connection closes, starting it again whenever it
    /// stops. Needs a Tokio runtime.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioOutput`] when `PipeWire` can't be reached or has
    /// no output to play on.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn play_connections(self: &Arc<Self>) -> Result<(), MediaError> {
        self.chosen_device(AudioDirection::Output)
            .map_err(|unusable| MediaError::NoAudioOutput {
                message: unusable.into_message(AudioDirection::Output),
            })?;
        let mut state = self.state();
        if state.playing.is_none() {
            let engine = Arc::clone(self);
            let start = move |stopped| {
                let target = engine
                    .chosen_device(AudioDirection::Output)
                    .map_err(|unusable| unusable.into_message(AudioDirection::Output))?;
                let mix = Arc::clone(&engine.mix);
                pipewire::play(target, move |out| lock(&mix).fill(out), stopped).map_err(|error| error.to_string())
            };
            let playing = supervise(start, self.output_chosen.subscribe(), self.playback.clone());
            state.playing = Some(tokio::spawn(playing));
        }
        Ok(())
    }

    /// Sends the microphone at the volume that was set.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn apply_microphone_volume(&self) {
        let gain = capture_gain(self.state().microphone_volume);
        if !LkRuntime::instance().pc_factory().set_capture_gain(gain) {
            tracing::warn!("WebRTC has no audio processing to set the microphone's volume with");
        }
    }

    /// Takes in a change of the machine's devices: moves to the system's
    /// default where the device in use went away or the default is another
    /// now, and reports each device that went away. The machine is asked
    /// with nothing locked.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn follow_devices(&self, audio: &PlatformAudio) -> Vec<MediaEvent> {
        let mut events = Vec::new();
        for direction in FOLLOWED_DIRECTIONS {
            let Some(in_use) = self.state().in_use(direction).clone() else {
                continue;
            };
            let list = list_devices(audio, direction);
            let change = in_use.after(&list);
            if change == DeviceChange::None {
                continue;
            }
            let Some(default) = list.select(&DeviceChoice::SystemDefault) else {
                continue;
            };
            if let Err(unusable) = switch_device(audio, direction, default.index) {
                let error = unusable.into_message(direction);
                tracing::warn!(error, ?direction, "couldn't move to the system's default device");
                continue;
            }
            if let DeviceChange::FellBack { gone, now } = change {
                events.push(MediaEvent::DeviceFellBack { direction, gone, now });
            }
            self.set_in_use(direction, default.in_use);
        }
        events
    }
}

/// The directions whose devices `WebRTC` captures from or plays on, and
/// so follows as the machine's devices change.
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
const FOLLOWED_DIRECTIONS: [AudioDirection; 2] = [AudioDirection::Input, AudioDirection::Output];

/// The inputs or the outputs `WebRTC` lists now.
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
fn list_devices(audio: &PlatformAudio, direction: AudioDirection) -> Listed {
    match direction {
        AudioDirection::Input => Listed::read(audio.recording_devices().map(|device| device.name)),
        AudioDirection::Output => Listed::read(audio.playout_devices().map(|device| device.name)),
    }
}

/// Moves capture or playout to the device at `index` of `WebRTC`'s list,
/// also while it is running.
///
/// # Errors
///
/// `WebRTC` couldn't switch to it.
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
fn switch_device(audio: &PlatformAudio, direction: AudioDirection, index: usize) -> Result<(), DeviceUnusable> {
    let switched = match direction {
        AudioDirection::Input => audio.switch_recording_device_by_index(index),
        AudioDirection::Output => audio.switch_playout_device_by_index(index),
    };
    switched.map_err(|error| DeviceUnusable::NotSwitched {
        message: error.to_string(),
    })
}

#[async_trait]
impl MediaEngine for LiveKitEngine {
    async fn connect(
        &self,
        url: &str,
        token: &str,
        encryption: MediaEncryption,
    ) -> Result<Box<dyn MediaConnection>, MediaError> {
        // Before anything is dialled: a machine with nothing to play on
        // connects to nothing.
        let open = self.audio.count_open();
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        let audio = self.open_audio_output()?;
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        self.audio.play_connections()?;
        let keys = (encryption == MediaEncryption::PerSender).then(build_key_provider);
        let (room, events) = connect_room(url, token, room_options(keys.as_ref())).await?;
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let (microphone_stops, microphone_stopped) = unbounded_channel();
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let playback = {
            let mut playback = self.audio.playback.subscribe();
            // One opened while the sound isn't played says so first.
            if playback.borrow().is_some() {
                playback.mark_changed();
            }
            playback
        };
        Ok(Box::new(LiveKitConnection {
            room,
            events,
            keys,
            #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
            audio,
            #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
            devices_changed: self.audio.devices_changed.subscribe(),
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            id: self.audio.next_connection.fetch_add(1, Ordering::Relaxed),
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            playback,
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            readers: HashMap::new(),
            open,
            publishing: None,
            mute: Arc::new(MicrophoneMute::default()),
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            microphone: Arc::new(Mutex::new(None)),
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            microphone_stopped,
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            microphone_stops,
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            input_chosen: self.audio.input_chosen.subscribe(),
            #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
            volumes: Mutex::new(HashMap::new()),
            own_key_index: Arc::new(Mutex::new(None)),
            camera: Camera::Off,
            camera_track: None,
            camera_choice: self.camera.subscribe(),
            share: Share::Off,
            share_quality: self.share_quality.subscribe(),
            pictures: ConnectionPictures::new(self.pictures.clone()),
            voices: Vec::new(),
            pending: VecDeque::new(),
        }))
    }

    fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError> {
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        let (inputs, outputs) = {
            let audio = PlatformAudio::new().map_err(|error| AudioDevicesError {
                text: error.to_string(),
            })?;
            (
                list_devices(&audio, AudioDirection::Input),
                list_devices(&audio, AudioDirection::Output),
            )
        };
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let (inputs, outputs) = {
            let listed = |direction| {
                pipewire::devices(direction)
                    .map(|devices| devices.list().clone())
                    .map_err(|error| AudioDevicesError {
                        text: error.to_string(),
                    })
            };
            (listed(AudioDirection::Input)?, listed(AudioDirection::Output)?)
        };
        Ok(AudioDevices {
            inputs: inputs.devices(),
            default_input: inputs.default_name().map(DeviceName::from),
            outputs: outputs.devices(),
            default_output: outputs.default_name().map(DeviceName::from),
        })
    }

    fn choose_input(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        self.audio.state().input = choice.clone();
        self.move_input()
    }

    fn choose_output(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        self.audio.state().output = choice.clone();
        self.move_output()
    }

    fn set_microphone_volume(&self, volume: Volume) {
        self.audio.state().microphone_volume = volume;
        // With no connection open there is no audio processing to set it
        // on; publishing the microphone sets it. A capture through
        // PipeWire reads it for each batch it sends.
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        if self.audio.is_open() {
            self.audio.apply_microphone_volume();
        }
    }

    fn cameras(&self) -> Cameras {
        list_cameras()
    }

    fn choose_camera(&self, choice: &CameraChoice) {
        // A connection that captures the camera moves to this one.
        self.camera.send_if_modified(|chosen| {
            let changes = chosen != choice;
            chosen.clone_from(choice);
            changes
        });
    }

    fn screen_sharing(&self) -> ScreenSharing {
        SCREEN_SHARING
    }

    fn set_share_quality(&self, quality: ShareQuality) {
        // A connection that shares captures at this from here on.
        self.share_quality.send_if_modified(|chosen| {
            let changes = *chosen != quality;
            *chosen = quality;
            changes
        });
    }
}

impl LiveKitEngine {
    /// The frames of the pictures its connections carry, for whatever
    /// draws them.
    #[must_use]
    pub fn picture_frames(&self) -> PictureFrames {
        self.pictures.clone()
    }

    /// Turns `WebRTC`'s audio device on, which plays every subscribed track
    /// on the chosen output; `LiveKit` turns it off with the last one
    /// dropped. The machine's device changes are watched from here on.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioOutput`] when the device can't be initialised, or
    /// lists no output.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn open_audio_output(&self) -> Result<PlatformAudio, MediaError> {
        let audio = PlatformAudio::new().map_err(|error| MediaError::NoAudioOutput {
            message: error.to_string(),
        })?;
        // The microphone is captured through PipeWire; `WebRTC` recording
        // too would mix its own capture into the track.
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        LkRuntime::instance().pc_factory().set_adm_recording_enabled(false);
        self.audio
            .use_chosen(&audio, AudioDirection::Output)
            .map_err(|unusable| MediaError::NoAudioOutput {
                message: unusable.into_message(AudioDirection::Output),
            })?;
        let devices_changed = self.audio.devices_changed.clone();
        // LiveKit makes WebRTC anew once every connection has closed, so
        // each connection sets the handler, one at a time.
        let _one_at_a_time = lock(&self.audio.watching);
        // Called on one of the system's audio threads, which must not be
        // made to wait: the connections read the devices on their own.
        LkRuntime::instance().pc_factory().set_devices_updated_handler(move || {
            devices_changed.send_replace(());
        });
        Ok(audio)
    }

    /// Moves playback to the output that was chosen, while the call is
    /// played.
    ///
    /// # Errors
    ///
    /// `WebRTC` couldn't switch to it.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn move_output(&self) -> Result<(), DeviceNotUsed> {
        self.use_chosen_if_in_use(AudioDirection::Output)
    }

    /// Has playback start anew on the output that was chosen, while the
    /// call is played.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached, or has no such output.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn move_output(&self) -> Result<(), DeviceNotUsed> {
        if self.audio.state().output_in_use.is_none() {
            return Ok(());
        }
        self.audio
            .chosen_device(AudioDirection::Output)
            .map_err(|unusable| DeviceNotUsed {
                message: unusable.into_message(AudioDirection::Output),
            })?;
        self.audio.output_chosen.send_replace(());
        Ok(())
    }

    /// Moves capture to the input that was chosen, when one is in use.
    ///
    /// # Errors
    ///
    /// `WebRTC` couldn't switch to it.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn move_input(&self) -> Result<(), DeviceNotUsed> {
        self.use_chosen_if_in_use(AudioDirection::Input)
    }

    /// Has the connection capturing move to the input that was chosen,
    /// when one is in use; it reports a failure itself.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    #[expect(clippy::unnecessary_wraps, reason = "the result other builds give")]
    fn move_input(&self) -> Result<(), DeviceNotUsed> {
        if self.audio.state().input_in_use.is_some() {
            self.audio.input_chosen.send_replace(());
        }
        Ok(())
    }

    /// Moves to what was chosen for `direction` when a device of that
    /// direction is in use; one chosen while none is, is used from the next
    /// call on.
    ///
    /// # Errors
    ///
    /// `WebRTC` couldn't switch to it.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn use_chosen_if_in_use(&self, direction: AudioDirection) -> Result<(), DeviceNotUsed> {
        if self.audio.state().in_use(direction).is_none() {
            return Ok(());
        }
        let audio = PlatformAudio::new().map_err(|error| DeviceNotUsed {
            message: error.to_string(),
        })?;
        self.audio
            .use_chosen(&audio, direction)
            .map_err(|unusable| DeviceNotUsed {
                message: unusable.into_message(direction),
            })
    }
}

/// `LiveKit`'s options for a room whose senders encrypt with `keys`; `None`
/// for an unencrypted call.
fn room_options(keys: Option<&KeyProvider>) -> RoomOptions {
    let mut options = RoomOptions::default();
    options.encryption = keys.cloned().map(|key_provider| E2eeOptions {
        encryption_type: EncryptionType::Gcm,
        key_provider,
    });
    options
}

/// Connects to the room `token` is for on the backend at `url`, and returns
/// it with what happens to it. Logs why it couldn't in `LiveKit`'s words.
///
/// # Errors
///
/// [`MediaError::Unreachable`] when the backend gives no answer;
/// [`MediaError::Other`] for anything else `LiveKit` reports.
async fn connect_room(
    url: &str,
    token: &str,
    options: RoomOptions,
) -> Result<(Room, UnboundedReceiver<RoomEvent>), MediaError> {
    choose_tls_backend();
    Room::connect(url, token, options).await.map_err(|error| {
        tracing::warn!(%error, "LiveKit couldn't connect");
        media_error(&error)
    })
}

/// Makes AWS-LC the TLS backend of every rustls connection that names none,
/// `LiveKit`'s websocket among them. The build holds two backends (AWS-LC
/// and ring), and rustls panics when asked to pick between them.
fn choose_tls_backend() {
    // Fails when a backend is chosen already, which then stays.
    drop(aws_lc_rs::default_provider().install_default());
}

/// Closes `room`; a room `LiveKit` has closed by itself, as it does when a
/// call ends, is closed already.
async fn close(room: &Room) {
    match room.close().await {
        Ok(()) | Err(RoomError::AlreadyClosed) => {}
        Err(error) => tracing::warn!(%error, "closing the LiveKit room failed"),
    }
}

/// A key provider that derives and ratchets keys as Element Call does:
/// each sender has its own keys, derived with HKDF.
fn build_key_provider() -> KeyProvider {
    KeyProvider::new(KeyProviderOptions {
        ratchet_window_size: RATCHET_WINDOW,
        key_ring_size: KEY_RING_SIZE,
        key_derivation_algorithm: KeyDerivationAlgorithm::HKDF,
        ..KeyProviderOptions::default()
    })
}

/// A `LiveKit` room this device listens and speaks in.
struct LiveKitConnection {
    /// The room.
    room: Room,
    /// What happens to the room.
    events: UnboundedReceiver<RoomEvent>,
    /// The senders' keys; `None` for an unencrypted call.
    keys: Option<KeyProvider>,
    /// Keeps `WebRTC`'s audio device on until the connection is left.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    audio: PlatformAudio,
    /// Marked as changed each time the machine's devices change.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    devices_changed: watch::Receiver<()>,
    /// What the connection is told apart by in the mix.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    id: ConnectionId,
    /// Why the call's sound isn't played, as each change of it comes.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    playback: watch::Receiver<Option<String>>,
    /// What reads each subscribed audio track into the mix, by its id.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    readers: HashMap<String, Reader>,
    /// Counts the connection as open, and holds the audio it shares.
    open: OpenConnection,
    /// The microphone being published; `None` while none is.
    publishing: Option<SyncWrapper<BoxFuture<'static, Result<(), MicrophoneError>>>>,
    /// Whether the microphone is muted, and its track once there is one.
    mute: Arc<MicrophoneMute>,
    /// The microphone's capture through `PipeWire`, once it is published.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    microphone: Arc<Mutex<Option<PipeWireMicrophone>>>,
    /// Why `PipeWire` stopped capturing the microphone, as it says.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    microphone_stopped: UnboundedReceiver<String>,
    /// Where a capture tells why it stopped.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    microphone_stops: UnboundedSender<String>,
    /// Marked as changed each time another input is chosen.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    input_chosen: watch::Receiver<()>,
    /// What each sound of each identity is played at, when it was set.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    volumes: Mutex<HashMap<(String, Sound), PlayedVolume>>,
    /// Which of this device's keys its frames are encrypted with, once one
    /// was set.
    own_key_index: Arc<Mutex<Option<u8>>>,
    /// The camera: off, starting or captured.
    camera: Camera,
    /// The camera's track once it was published. It stays published
    /// while the camera is off, and isn't sent then.
    camera_track: Option<CameraTrack>,
    /// The camera that is chosen, and each change of it.
    camera_choice: watch::Receiver<CameraChoice>,
    /// This device's share.
    share: Share,
    /// How a share is sent, and each change of it.
    share_quality: watch::Receiver<ShareQuality>,
    /// The pictures the connection carries.
    pictures: ConnectionPictures,
    /// The voices as last reported.
    voices: Vec<MediaVoice>,
    /// The events yet to be reported, oldest first.
    pending: VecDeque<MediaEvent>,
}

/// A share being started.
type StartingShare = BoxFuture<'static, Result<ShareStart, ShareUnsent>>;

/// This device's share on a connection.
#[derive(Default)]
enum Share {
    /// Nothing is shared.
    #[default]
    Off,
    /// The person is picking, or what they picked is being published.
    Starting {
        /// Resolves with how starting it went.
        starting: SyncWrapper<StartingShare>,
        /// Whether it is still wanted: turned off, it ends without being
        /// sent.
        wanted: Arc<ShareSwitch>,
    },
    /// It is captured and sent.
    On(SyncWrapper<StartedShare>),
}

/// What a connection waits for next.
enum Next {
    /// Something happened to the room; `None` once it is gone.
    Room(Option<Box<RoomEvent>>),
    /// The machine's devices changed.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    Devices,
    /// The call's sound stopped being played, or is played again.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    Playback,
    /// The microphone was published, or couldn't be.
    Published(Result<(), MicrophoneError>),
    /// `PipeWire` stopped capturing the microphone, for the reason it gives.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    MicrophoneStopped(String),
    /// Another input was chosen.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    InputChosen,
    /// The camera's start ended.
    CameraStarted(Result<CameraStart, CameraUnsent>),
    /// The camera stopped giving frames.
    CameraStopped(CameraError),
    /// Another camera was chosen.
    CameraChosen,
    /// Starting the share ended: it is sent, the person ended it, it was
    /// stopped meanwhile, or it couldn't be sent.
    ShareStartEnded(Result<ShareStart, ShareUnsent>),
    /// The share is over.
    ShareOver(ShareOver),
    /// The share is to be sent another way.
    ShareQualityChosen,
}

#[async_trait]
impl MediaConnection for LiveKitConnection {
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>) {
        let Some(keys) = &self.keys else {
            return;
        };
        let identity = ParticipantIdentity(identity.to_owned());
        if !keys.set_key(&identity, i32::from(index), key) {
            tracing::warn!(%identity, index, "LiveKit refused a media key");
        }
        // LiveKit keeps encrypting with the index it started on; this
        // device's frames move to the key just set.
        if identity == self.room.local_participant().identity() {
            *lock(&self.own_key_index) = Some(index);
            encrypt_with_key_at(self.room.e2ee_manager(), &identity, index);
        }
    }

    fn publish_microphone(&mut self, muted: bool) {
        self.mute.set_muted(muted);
        // One still being published is muted as asked from when its track
        // is made.
        if self.publishing.is_none() {
            let publishing = NewMicrophone::of(self).publish();
            self.publishing = Some(SyncWrapper::new(publishing.boxed()));
        }
    }

    fn set_muted(&self, muted: bool) {
        self.mute.set_muted(muted);
    }

    fn set_volume(&self, identity: &str, volume: PlayedVolume) {
        self.play_at(identity, Sound::Voice, volume);
    }

    fn start_camera(&mut self) {
        let (room, choice, track) = (&self.room, &self.camera_choice, &self.camera_track);
        self.camera
            .turn_on(|wanted| begin_camera(room.local_participant(), choice.borrow().clone(), track.clone(), wanted));
    }

    fn stop_camera(&mut self) {
        self.camera.turn_off();
        if let Some(track) = &self.camera_track {
            track.set_muted(true);
        }
        self.pictures.hide_own_camera();
        self.report_pictures();
    }

    fn start_share(&mut self) {
        match &self.share {
            Share::Off => self.begin_share(),
            // One being stopped is asked for again once it has stopped.
            Share::Starting { starting: _, wanted } => wanted.turn_on(),
            Share::On(_) => {}
        }
    }

    fn pick_share_again(&mut self) {
        if let Share::On(shared) = &mut self.share {
            shared.get_mut().pick_again();
        }
    }

    fn stop_share(&mut self) {
        match &self.share {
            Share::Off => {}
            // It ends by itself, with nothing left sent.
            Share::Starting { starting: _, wanted } => wanted.turn_off(),
            Share::On(_) => self.end_share(),
        }
    }

    fn set_share_volume(&self, identity: &str, volume: PlayedVolume) {
        self.play_at(identity, Sound::Share, volume);
    }

    async fn next_event(&mut self) -> Option<MediaEvent> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Some(event);
            }
            match self.wait().await {
                Next::Room(event) => {
                    let event = event?;
                    if let RoomEvent::Disconnected { reason } = &*event {
                        tracing::warn!(?reason, "LiveKit ended the room");
                    }
                    self.take_in(&event);
                }
                #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
                Next::Devices => {
                    let fell_back = self.open.0.follow_devices(&self.audio);
                    self.pending.extend(fell_back);
                    self.pending.push_back(MediaEvent::InputsChanged);
                }
                #[cfg(all(target_os = "linux", feature = "pipewire"))]
                Next::Playback => {
                    let lost = self.playback.borrow_and_update().clone();
                    self.pending.push_back(match lost {
                        Some(message) => MediaEvent::PlaybackLost { message },
                        None => MediaEvent::PlaybackBack,
                    });
                }
                Next::Published(published) => {
                    self.publishing = None;
                    self.pending.push_back(match published {
                        Ok(()) => MediaEvent::MicrophoneSent,
                        Err(error) => MediaEvent::MicrophoneNotSent(error),
                    });
                }
                #[cfg(all(target_os = "linux", feature = "pipewire"))]
                Next::MicrophoneStopped(cause) => {
                    let message = messages::pipewire_stopped(&cause);
                    self.give_up_microphone(MicrophoneError::InputNotOpened { message })
                        .await;
                }
                #[cfg(all(target_os = "linux", feature = "pipewire"))]
                Next::InputChosen => self.move_microphone().await,
                Next::CameraStarted(started) => self.take_in_camera_start(started),
                Next::CameraStopped(error) => self.give_up_camera(error.into()),
                Next::CameraChosen => {
                    // One still being started moves when it has started.
                    if matches!(self.camera, Camera::On(_)) {
                        self.capture_camera();
                    }
                }
                Next::ShareStartEnded(started) => self.take_in_share_start(started),
                Next::ShareOver(over) => {
                    self.end_share();
                    self.pending.push_back(match over {
                        ShareOver::ByPerson => MediaEvent::ShareEnded,
                        ShareOver::Unsent(unsent) => MediaEvent::ShareNotSent(unsent),
                    });
                }
                Next::ShareQualityChosen => {
                    let quality = *self.share_quality.borrow_and_update();
                    if let Share::On(shared) = &mut self.share {
                        shared.get_mut().set_quality(quality);
                    }
                }
            }
        }
    }

    async fn disconnect(mut self: Box<Self>) {
        // LiveKit can take a while to close a room; its audio stops now,
        // and so do the share's picker and capture.
        self.share = Share::Off;
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        lock(&self.microphone).take();
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        drop(self.audio);
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        self.readers.clear();
        close(&self.room).await;
    }
}

/// What `event` means for the connection; `None` for one about who is in the
/// room and what they publish.
fn media_event(event: &RoomEvent) -> Option<MediaEvent> {
    if matches!(event, RoomEvent::Reconnecting) {
        return Some(MediaEvent::Reconnecting);
    }
    if matches!(event, RoomEvent::Reconnected) {
        return Some(MediaEvent::Reconnected);
    }
    if let RoomEvent::Disconnected { reason } = event {
        return Some(MediaEvent::Ended(media_end(*reason)));
    }
    None
}

impl LiveKitConnection {
    /// Has `sound` of the participant `identity` played at `volume`, now
    /// and whenever a track of it starts.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn play_at(&self, identity: &str, sound: Sound, volume: PlayedVolume) {
        lock(&self.open.0.mix).set_volume(identity, sound, volume);
    }

    /// Has `sound` of the participant `identity` played at `volume`, now
    /// and whenever a track of it starts.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    fn play_at(&self, identity: &str, sound: Sound, volume: PlayedVolume) {
        lock(&self.volumes).insert((identity.to_owned(), sound), volume);
        let participants = self.room.remote_participants();
        if let Some(participant) = participants.get(&ParticipantIdentity(identity.to_owned())) {
            play_at(participant, sound, volume);
        }
    }
    /// Waits for the room's next event, the next change of the machine's
    /// devices or of the chosen camera, the microphone being published, or
    /// the camera starting or stopping. Nothing is lost when this stops
    /// being awaited.
    async fn wait(&mut self) -> Next {
        let mut room = pin!(self.events.recv());
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        let mut devices = pin!(self.devices_changed.changed());
        // Fused: the engine, and with it the playback's changes, may be gone.
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let mut playback = pin!(self.playback.changed().fuse());
        // Fused: the engine, and with it the choice's changes, may be gone.
        let mut chosen = pin!(self.camera_choice.changed().fuse());
        let publishing = &mut self.publishing;
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let microphone_stopped = &mut self.microphone_stopped;
        // Fused: the engine, and with it the choice's changes, may be gone.
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let mut input_chosen = pin!(self.input_chosen.changed().fuse());
        let camera = &mut self.camera;
        let mut quality = pin!(self.share_quality.changed().fuse());
        let share = &mut self.share;
        poll_fn(|cx| {
            if let Poll::Ready(event) = room.as_mut().poll(cx) {
                return Poll::Ready(Next::Room(event.map(Box::new)));
            }
            // The engine, which the connection holds, keeps the sender.
            #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
            if devices.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Next::Devices);
            }
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            if matches!(playback.as_mut().poll(cx), Poll::Ready(Ok(()))) {
                return Poll::Ready(Next::Playback);
            }
            if let Some(publishing) = publishing
                && let Poll::Ready(published) = publishing.get_mut().as_mut().poll(cx)
            {
                return Poll::Ready(Next::Published(published));
            }
            // A capture that stops while its track is being published is
            // given up once that is over. The connection keeps a sender.
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            if publishing.is_none()
                && let Poll::Ready(Some(cause)) = microphone_stopped.poll_recv(cx)
            {
                return Poll::Ready(Next::MicrophoneStopped(cause));
            }
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            if matches!(input_chosen.as_mut().poll(cx), Poll::Ready(Ok(()))) {
                return Poll::Ready(Next::InputChosen);
            }
            match camera {
                Camera::Off => {}
                Camera::Starting { starting, wanted: _ } => {
                    if let Poll::Ready(started) = starting.get_mut().as_mut().poll(cx) {
                        return Poll::Ready(Next::CameraStarted(started));
                    }
                }
                Camera::On(captured) => {
                    if let Poll::Ready(error) = captured.get_mut().poll_stopped(cx) {
                        return Poll::Ready(Next::CameraStopped(error));
                    }
                }
            }
            if matches!(chosen.as_mut().poll(cx), Poll::Ready(Ok(()))) {
                return Poll::Ready(Next::CameraChosen);
            }
            match share {
                Share::Off => {}
                Share::Starting { starting, wanted: _ } => {
                    if let Poll::Ready(started) = starting.get_mut().as_mut().poll(cx) {
                        return Poll::Ready(Next::ShareStartEnded(started));
                    }
                }
                Share::On(shared) => {
                    if let Poll::Ready(over) = shared.get_mut().poll_over(cx) {
                        return Poll::Ready(Next::ShareOver(over));
                    }
                }
            }
            if matches!(quality.as_mut().poll(cx), Poll::Ready(Ok(()))) {
                return Poll::Ready(Next::ShareQualityChosen);
            }
            Poll::Pending
        })
        .await
    }

    /// Starts capturing the chosen camera and sending it, in place of
    /// whatever of the camera ran.
    fn capture_camera(&mut self) {
        let choice = self.camera_choice.borrow().clone();
        let (participant, track) = (self.room.local_participant(), self.camera_track.clone());
        self.camera = Camera::starting(|wanted| begin_camera(participant, choice, track, wanted));
    }

    /// Stops capturing the microphone and takes its track down because of
    /// `error`, and reports it; publishing it again starts anew.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    async fn give_up_microphone(&mut self, error: MicrophoneError) {
        lock(&self.microphone).take();
        if let Some(track) = self.mute.release_track() {
            let participant = self.room.local_participant();
            if let Err(error) = participant.unpublish_track(&track.sid()).await {
                tracing::warn!(%error, "the microphone's track couldn't be taken down");
            }
        }
        self.pending.push_back(MediaEvent::MicrophoneNotSent(error));
    }

    /// Moves the microphone's capture to the input that was chosen; one
    /// not captured yet starts on it.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    async fn move_microphone(&mut self) {
        let engine = Arc::clone(&self.open.0);
        let moved = {
            let mut microphone = lock(&self.microphone);
            // The old capture stops before the new one starts, so the two
            // never feed the source at once.
            let Some(PipeWireMicrophone { source, capture }) = microphone.take() else {
                return;
            };
            drop(capture);
            engine
                .chosen_device(AudioDirection::Input)
                .map_err(MicrophoneError::from)
                .and_then(|target| {
                    let capture = capture_microphone(target, &source, &engine, self.microphone_stops.clone())?;
                    *microphone = Some(PipeWireMicrophone { source, capture });
                    Ok(())
                })
        };
        if let Err(error) = moved {
            self.give_up_microphone(error).await;
        }
    }

    /// Turns the camera off because of `error`, and reports it.
    fn give_up_camera(&mut self, error: CameraUnsent) {
        self.stop_camera();
        self.pending.push_back(MediaEvent::CameraNotSent(error));
    }

    /// Takes in how the camera's start went, which ends it: keeps a
    /// capture that is still wanted and reports it, and drops one that
    /// isn't. A track the start published is kept either way.
    fn take_in_camera_start(&mut self, started: Result<CameraStart, CameraUnsent>) {
        let wanted = self.camera.wants_start();
        self.camera = Camera::Off;
        let started = match started {
            Ok(CameraStart::Started(started)) => started,
            // Turned off and on again while it started.
            Ok(CameraStart::TurnedOff) if wanted => return self.capture_camera(),
            Ok(CameraStart::TurnedOff) => return,
            Err(error) => return self.give_up_camera(error),
        };
        let track = started.track().clone();
        let is_chosen = *started.choice() == *self.camera_choice.borrow();
        // Sent only once the camera that is wanted is captured.
        track.set_muted(!(wanted && is_chosen));
        self.camera_track = Some(track);
        if !wanted {
            // Turned off while it started: the capture ends here.
            return;
        }
        if !is_chosen {
            // Another camera was chosen while this one started.
            return self.capture_camera();
        }
        let identity = self.room.local_participant().identity();
        self.pictures.show_own_camera(identity.as_str(), started.feed().clone());
        self.camera = Camera::On(SyncWrapper::new(started));
        self.pending.push_back(MediaEvent::CameraSent);
        self.report_pictures();
    }

    /// Asks the person what to share, then captures and sends it.
    fn begin_share(&mut self) {
        let quality = *self.share_quality.borrow();
        let wanted = Arc::new(ShareSwitch::on());
        let starting = start_share(self.room.local_participant(), quality, Arc::clone(&wanted));
        self.share = Share::Starting {
            starting: SyncWrapper::new(starting.boxed()),
            wanted,
        };
    }

    /// Stops capturing a share that is sent, takes its tracks away from
    /// the backend and its picture away.
    fn end_share(&mut self) {
        match mem::take(&mut self.share) {
            Share::On(shared) => {
                shared.into_inner().stop();
                self.pictures.hide_own_share();
                self.report_pictures();
            }
            other @ (Share::Off | Share::Starting { starting: _, wanted: _ }) => self.share = other,
        }
    }

    /// Takes in how starting the share went: keeps one that is still
    /// wanted and reports it, and stops one that isn't.
    fn take_in_share_start(&mut self, started: Result<ShareStart, ShareUnsent>) {
        let Share::Starting { starting: _, wanted } = mem::take(&mut self.share) else {
            return;
        };
        match started {
            Ok(ShareStart::Started(started)) if wanted.is_on() => {
                // The quality may have changed while the person picked.
                started.set_quality(*self.share_quality.borrow_and_update());
                let identity = self.room.local_participant().identity();
                self.pictures.show_own_share(identity.as_str(), started.feed().clone());
                self.share = Share::On(SyncWrapper::new(started));
                self.pending.push_back(MediaEvent::ShareSent);
                self.report_pictures();
            }
            Ok(ShareStart::Started(started)) => started.stop(),
            Ok(ShareStart::EndedByPerson) => self.pending.push_back(MediaEvent::ShareEnded),
            // Stopped, then asked for again while it was stopping.
            Ok(ShareStart::StoppedMeanwhile) => {
                if wanted.is_on() {
                    self.begin_share();
                }
            }
            Err(error) => self.pending.push_back(MediaEvent::ShareNotSent(error)),
        }
    }

    /// Whether the backend lacks a track of a share that is sent. A
    /// picture being published again isn't counted: it reports its own
    /// failure.
    fn has_lost_share(&mut self) -> bool {
        let Share::On(shared) = &mut self.share else {
            return false;
        };
        let has_picture = shared.get_mut().has_picture_published();
        (has_picture && !self.publishes(TrackSource::Screenshare)) || !self.publishes(TrackSource::ScreenshareAudio)
    }

    /// Queues the pictures when they differ from the ones reported last.
    fn report_pictures(&mut self) {
        if let Some(pictures) = self.pictures.take_change() {
            self.pending.push_back(MediaEvent::Pictures(pictures));
        }
    }

    /// Takes in something that happened to the room: queues what the core
    /// is told of it, and plays a newly subscribed track at its sender's
    /// volume.
    fn take_in(&mut self, event: &RoomEvent) {
        if let Some(event) = media_event(event) {
            self.pending.push_back(event);
        }
        if matches!(event, RoomEvent::Reconnected) {
            // LiveKit publishes the tracks again by itself, and only logs
            // one it couldn't. A track it dropped is forgotten, so the
            // next start publishes a new one.
            if !self.publishes_camera() {
                self.camera_track = None;
                if matches!(self.camera, Camera::On(_)) {
                    self.give_up_camera(CameraUnsent::NotSentAgain);
                }
            }
            if self.has_lost_share() {
                self.end_share();
                self.pending
                    .push_back(MediaEvent::ShareNotSent(ShareUnsent::NotSentAgain));
            }
        }
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        self.follow_tracks(event);
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        if let RoomEvent::TrackSubscribed {
            track: _,
            publication: _,
            participant,
        } = event
        {
            for sound in [Sound::Voice, Sound::Share] {
                let identity = participant.identity().as_str().to_owned();
                let volume = lock(&self.volumes).get(&(identity, sound)).copied();
                if let Some(volume) = volume {
                    play_at(participant, sound, volume);
                }
            }
        }
        if matches!(
            event,
            RoomEvent::LocalTrackRepublished {
                previous_sid: _,
                publication: _,
                track: _,
                participant: _
            }
        ) && let Some(index) = *lock(&self.own_key_index)
        {
            // LiveKit published the track anew after a full reconnect:
            // moves its encryption to the key index set last.
            let own = self.room.local_participant().identity();
            encrypt_with_key_at(self.room.e2ee_manager(), &own, index);
        }
        if changes_voices(event) {
            let voices = voices_in(&self.room);
            if voices != self.voices {
                self.voices.clone_from(&voices);
                self.pending.push_back(MediaEvent::Voices(voices));
            }
        }
        if changes_pictures(event)
            && let Some(pictures) = self.pictures.follow(&self.room)
        {
            self.pending.push_back(MediaEvent::Pictures(pictures));
        }
    }

    /// Reads each audio track subscribed in `event` into the mix, and takes
    /// out each that `event` ends.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn follow_tracks(&mut self, event: &RoomEvent) {
        if let RoomEvent::TrackSubscribed {
            track: RemoteTrack::Audio(track),
            publication,
            participant,
        } = event
        {
            let sid = publication.sid().to_string();
            // Out of the mix before its new reader is in: they share a key.
            self.readers.remove(&sid);
            let key = TrackKey {
                connection: self.id,
                sid: sid.clone(),
            };
            let sound = Sound::of(publication.source());
            let identity = participant.identity().as_str().to_owned();
            let reader = Reader::start(track.rtc_track(), Arc::clone(&self.open.0.mix), key, identity, sound);
            self.readers.insert(sid, reader);
        }
        if let RoomEvent::TrackUnsubscribed {
            track: _,
            publication,
            participant: _,
        } = event
        {
            self.readers.remove(&publication.sid().to_string());
        }
        if let RoomEvent::ParticipantDisconnected(participant) = event {
            let identity = participant.identity();
            self.readers.retain(|_, reader| reader.identity() != identity.as_str());
        }
    }

    /// Whether the room has this device's camera published.
    fn publishes_camera(&self) -> bool {
        self.publishes(TrackSource::Camera)
    }

    /// Whether the room has a track of this device's from `source`
    /// published.
    fn publishes(&self, source: TrackSource) -> bool {
        let publications = self.room.local_participant().track_publications();
        publications
            .into_values()
            .any(|publication| publication.source() == source)
    }
}

/// Whether `event` can change who is speaking or muted: someone came or
/// went, a track was published, unpublished, muted or unmuted, or the
/// speakers changed.
const fn changes_voices(event: &RoomEvent) -> bool {
    matches!(
        event,
        RoomEvent::ActiveSpeakersChanged { speakers: _ }
            | RoomEvent::ParticipantConnected(_)
            | RoomEvent::ParticipantDisconnected(_)
            | RoomEvent::TrackPublished {
                publication: _,
                participant: _
            }
            | RoomEvent::TrackUnpublished {
                publication: _,
                participant: _
            }
            | RoomEvent::TrackMuted {
                participant: _,
                publication: _
            }
            | RoomEvent::TrackUnmuted {
                participant: _,
                publication: _
            }
            | RoomEvent::LocalTrackPublished {
                publication: _,
                track: _,
                participant: _
            }
            | RoomEvent::LocalTrackUnpublished {
                publication: _,
                participant: _
            }
            | RoomEvent::LocalTrackRepublished {
                previous_sid: _,
                publication: _,
                track: _,
                participant: _
            }
    )
}

/// Encrypts the frames of `own`, this device, with its key at `index` on
/// every track of its own that `e2ee` encrypts. `LiveKit` starts each
/// track at index 0.
fn encrypt_with_key_at(e2ee: &E2eeManager, own: &ParticipantIdentity, index: u8) {
    e2ee.frame_cryptors()
        .iter()
        .filter(|((identity, _), _)| identity == own)
        .for_each(|(_, cryptor)| cryptor.set_key_index(i32::from(index)));
}

/// The microphone captured through `PipeWire`, and where its sound goes.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
struct PipeWireMicrophone {
    /// Takes the cleaned sound for the microphone's track.
    source: NativeAudioSource,
    /// The capture; dropping it stops it.
    capture: StreamThread,
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
impl From<PipeWireError> for MicrophoneError {
    /// The microphone can't be captured because `PipeWire` can't be used.
    fn from(error: PipeWireError) -> Self {
        Self::InputNotOpened {
            message: error.to_string(),
        }
    }
}

/// Captures `target`, or the system's default for `None`, cleans it and
/// sends it to `source` at the volume `engine` holds. Why `PipeWire` stopped
/// goes to `stopped`.
///
/// # Errors
///
/// `PipeWire` can't be reached, or won't capture.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
fn capture_microphone(
    target: Option<String>,
    source: &NativeAudioSource,
    engine: &Arc<EngineAudio>,
    stopped: UnboundedSender<String>,
) -> Result<StreamThread, PipeWireError> {
    let (source, engine) = (source.clone(), Arc::clone(engine));
    let mut framer = Framer::default();
    let mut cleaner = Cleaner::default();
    let samples_per_channel = u32::try_from(FRAME_SAMPLES).unwrap_or(u32::MAX);
    pipewire::capture(
        target,
        move |samples| {
            let gain = capture_gain(engine.state().microphone_volume);
            framer.push(samples, |frame| {
                let Some(sound) = cleaner.clean(frame, gain) else {
                    return;
                };
                let frame = AudioFrame {
                    data: sound.as_slice().into(),
                    sample_rate: SAMPLE_RATE,
                    num_channels: 1,
                    samples_per_channel,
                };
                // A source with no queue takes the frame before it
                // returns, so this is over at its first poll.
                if let Some(Err(error)) = source.capture_frame(&frame).now_or_never() {
                    tracing::warn!(%error, "the microphone's sound wasn't taken");
                }
            });
        },
        stopped,
    )
}

/// This device's microphone, yet to be published on a connection.
struct NewMicrophone {
    /// Publishes it.
    participant: LocalParticipant,
    /// Encrypts its frames, in an encrypted call.
    e2ee: E2eeManager,
    /// Captures it.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    audio: PlatformAudio,
    /// Holds its capture through `PipeWire` once it is published.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    microphone: Arc<Mutex<Option<PipeWireMicrophone>>>,
    /// Where its capture tells why it stopped.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    stops: UnboundedSender<String>,
    /// The input chosen and the volume set.
    engine: Arc<EngineAudio>,
    /// Whether it is muted, and its track once made.
    mute: Arc<MicrophoneMute>,
    /// Which of this device's keys its frames are encrypted with.
    own_key_index: Arc<Mutex<Option<u8>>>,
}

impl NewMicrophone {
    /// The microphone `connection` is to publish.
    fn of(connection: &LiveKitConnection) -> Self {
        Self {
            participant: connection.room.local_participant(),
            e2ee: connection.room.e2ee_manager().clone(),
            #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
            audio: connection.audio.clone(),
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            microphone: Arc::clone(&connection.microphone),
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            stops: connection.microphone_stops.clone(),
            engine: Arc::clone(&connection.open.0),
            mute: Arc::clone(&connection.mute),
            own_key_index: Arc::clone(&connection.own_key_index),
        }
    }

    /// Publishes it, muted as `mute` says when its track is made, captured
    /// from the chosen input at the volume that was set, and encrypted with
    /// the key index set last. macOS is asked for the microphone first when
    /// it hasn't been, and this waits for the person's answer.
    ///
    /// # Errors
    ///
    /// The operating system refuses the microphone, the machine has no
    /// input or it can't be opened, or the backend doesn't take the track.
    async fn publish(self) -> Result<(), MicrophoneError> {
        match GuardedDevice::Microphone.access().await {
            Access::Allowed => {}
            Access::Refused | Access::Unanswered => return Err(MicrophoneError::Refused),
            Access::NotAsked { text } => {
                tracing::error!(error = text, "macOS couldn't be asked for the microphone");
                return Err(MicrophoneError::InputNotOpened { message: text });
            }
        }
        // Capture starts only now, so nothing is recorded before macOS
        // allows it.
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        let track = {
            self.engine.use_chosen(&self.audio, AudioDirection::Input)?;
            self.engine.apply_microphone_volume();
            LocalAudioTrack::create_audio_track(MICROPHONE_TRACK, self.audio.rtc_source())
        };
        // Held once the track is published: dropped before, it stops.
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let (track, captured) = {
            let target = self.engine.chosen_device(AudioDirection::Input)?;
            // Cleaned before it gets here: `WebRTC` leaves it as it is.
            let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 0);
            let capture = capture_microphone(target, &source, &self.engine, self.stops.clone())?;
            let track = LocalAudioTrack::create_audio_track(MICROPHONE_TRACK, RtcAudioSource::Native(source.clone()));
            (track, PipeWireMicrophone { source, capture })
        };
        // Muted as it is asked to be now, before it is published, so it is
        // never live for a moment; a mute set from here on reaches it.
        self.mute.take_track(track.clone());
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            ..TrackPublishOptions::default()
        };
        self.participant
            .publish_track(LocalTrack::Audio(track), options)
            .await
            .map_err(|error| MicrophoneError::NotTaken {
                message: error.to_string(),
            })?;
        // LiveKit has made the track's encryption by now, at index 0.
        if let Some(index) = *lock(&self.own_key_index) {
            encrypt_with_key_at(&self.e2ee, &self.participant.identity(), index);
        }
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        lock(&self.microphone).replace(captured);
        Ok(())
    }
}

/// What `value` holds. A poisoned lock only means a panic elsewhere; each
/// value is assigned whole.
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A track that can stop and resume being sent.
trait Mutable {
    /// Stops or resumes sending it; capture goes on either way.
    fn set_muted(&self, muted: bool);
}

impl Mutable for LocalAudioTrack {
    fn set_muted(&self, muted: bool) {
        if muted {
            self.mute();
        } else {
            self.unmute();
        }
    }
}

/// Whether the microphone is muted, and its track from the moment it is
/// made: the two change together, so the track is never in the other state.
struct MicrophoneMute<Track = LocalAudioTrack> {
    /// Whether it is muted, and the track that is muted with it.
    state: Mutex<MuteState<Track>>,
}

/// What a [`MicrophoneMute`] holds.
struct MuteState<Track> {
    /// Whether the microphone is muted.
    muted: bool,
    /// The microphone's track, once it is made.
    track: Option<Track>,
}

impl<Track> Default for MicrophoneMute<Track> {
    fn default() -> Self {
        Self {
            state: Mutex::new(MuteState {
                muted: false,
                track: None,
            }),
        }
    }
}

impl<Track: Mutable> MicrophoneMute<Track> {
    /// Mutes or unmutes the microphone: its track now when there is one,
    /// and one made later as it is made.
    fn set_muted(&self, muted: bool) {
        let mut state = lock(&self.state);
        state.muted = muted;
        if let Some(track) = &state.track {
            track.set_muted(muted);
        }
    }

    /// The microphone's track, which it no longer holds.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn release_track(&self) -> Option<Track> {
        lock(&self.state).track.take()
    }

    /// Makes `track` the microphone's, muted as the microphone is now.
    fn take_track(&self, track: Track) {
        let mut state = lock(&self.state);
        track.set_muted(state.muted);
        state.track = Some(track);
    }
}

/// Which of a participant's sounds.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Sound {
    /// Their voice: every audio track that isn't a screen share's.
    Voice,
    /// The sound of their screen share.
    Share,
}

impl Sound {
    /// The sound an audio track from `source` is.
    fn of(source: TrackSource) -> Self {
        if source == TrackSource::ScreenshareAudio {
            Self::Share
        } else {
            Self::Voice
        }
    }
}

/// Plays every audio track of `participant` that is subscribed and is
/// their `sound` at `volume`.
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
fn play_at(participant: &RemoteParticipant, sound: Sound, volume: PlayedVolume) {
    for publication in participant.track_publications().into_values() {
        if Sound::of(publication.source()) != sound {
            continue;
        }
        if let Some(RemoteTrack::Audio(track)) = publication.track() {
            track.rtc_track().set_volume(track_volume(volume));
        }
    }
}

/// How everyone in `room` sounds, this device included, in the order of
/// their identities.
fn voices_in(room: &Room) -> Vec<MediaVoice> {
    let local = room.local_participant();
    let own = Participant {
        identity: local.identity().0,
        is_speaking: local.is_speaking(),
        audio_level: local.audio_level(),
        microphone_muted: microphone_muted(
            local
                .track_publications()
                .into_values()
                .map(|publication| (publication.kind(), publication.source(), publication.is_muted())),
        ),
    };
    let others = room.remote_participants().into_values().map(|remote| Participant {
        identity: remote.identity().0,
        is_speaking: remote.is_speaking(),
        audio_level: remote.audio_level(),
        microphone_muted: microphone_muted(
            remote
                .track_publications()
                .into_values()
                .map(|publication| (publication.kind(), publication.source(), publication.is_muted())),
        ),
    });
    let mut voices: Vec<MediaVoice> = others.chain([own]).map(MediaVoice::from).collect();
    voices.sort_by(|one, other| one.identity.cmp(&other.identity));
    voices
}

/// Whether the microphone among `publications` (each one's kind, source
/// and whether it is muted) is muted; `None` when there is none. Shared
/// screen audio is no microphone.
fn microphone_muted(publications: impl IntoIterator<Item = (TrackKind, TrackSource, bool)>) -> Option<bool> {
    publications
        .into_iter()
        .find(|&(kind, source, _)| kind == TrackKind::Audio && source != TrackSource::ScreenshareAudio)
        .map(|(_, _, muted)| muted)
}

/// Why `LiveKit` says a room ended, as the core names it. (A function, since
/// both types belong to other crates.)
fn media_end(reason: DisconnectReason) -> MediaEnd {
    match reason {
        DisconnectReason::ParticipantRemoved => MediaEnd::Removed,
        DisconnectReason::RoomDeleted | DisconnectReason::RoomClosed => MediaEnd::Closed,
        DisconnectReason::DuplicateIdentity => MediaEnd::JoinedElsewhere,
        DisconnectReason::UnknownReason
        | DisconnectReason::ServerShutdown
        | DisconnectReason::StateMismatch
        | DisconnectReason::JoinFailure
        | DisconnectReason::Migration
        | DisconnectReason::SignalClose
        | DisconnectReason::ConnectionTimeout
        | DisconnectReason::MediaFailure => MediaEnd::Unreachable,
        other @ (DisconnectReason::ClientInitiated
        | DisconnectReason::UserUnavailable
        | DisconnectReason::UserRejected
        | DisconnectReason::SipTrunkFailure
        | DisconnectReason::AgentError) => MediaEnd::Other {
            message: format!("{other:?}"),
        },
    }
}

/// Why `LiveKit` couldn't connect, as the core names it: a backend that
/// gave no answer is unreachable, and one that answered, with any HTTP
/// status, is kept in `LiveKit`'s words.
fn media_error(error: &RoomError) -> MediaError {
    if is_unanswered(error) {
        MediaError::Unreachable
    } else {
        MediaError::Other {
            message: error.to_string(),
        }
    }
}

/// Whether `event` can change the pictures the room carries: a track of
/// someone else's starts, ends, or is muted or unmuted, someone leaves, or
/// the connection comes back.
const fn changes_pictures(event: &RoomEvent) -> bool {
    matches!(
        event,
        RoomEvent::TrackSubscribed {
            track: _,
            publication: _,
            participant: _
        } | RoomEvent::TrackUnsubscribed {
            track: _,
            publication: _,
            participant: _
        } | RoomEvent::TrackUnpublished {
            publication: _,
            participant: _
        } | RoomEvent::TrackMuted {
            participant: _,
            publication: _
        } | RoomEvent::TrackUnmuted {
            participant: _,
            publication: _
        } | RoomEvent::ParticipantDisconnected(_)
            | RoomEvent::Reconnected
    )
}

/// Whether `error` is the backend giving no answer: no connection to it,
/// or one that timed out or closed.
const fn is_unanswered(error: &RoomError) -> bool {
    matches!(
        error,
        RoomError::Engine(
            EngineError::Connection(_)
                | EngineError::Signal(SignalError::Connection(_) | SignalError::Timeout(_) | SignalError::Closed),
        )
    )
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use std::sync::Mutex;

    use livekit::rtc_engine::EngineError;
    use livekit::{DisconnectReason, RoomError, RoomEvent};
    use livekit_signaling::SignalError;
    use loaf_core::ports::media_engine::{MediaEnd, MediaError, MediaEvent};
    use tokio::net::TcpListener;

    use loaf_core::calls::{AudioDirection, DeviceChoice};

    use super::devices::InUse;
    use super::{
        EngineAudio, MicrophoneMute, Mutable, connect_room, lock, media_end, media_error, media_event, room_options,
    };

    /// The speakers, in use as the system's default.
    fn speakers() -> InUse {
        InUse {
            choice: DeviceChoice::SystemDefault,
            name: "Speakers".to_owned(),
        }
    }

    #[test]
    fn a_connection_opened_as_the_last_closes_keeps_its_output_in_use() {
        let audio = Arc::new(EngineAudio::default());
        let leaving = audio.count_open();
        audio.set_in_use(AudioDirection::Output, speakers());

        // The next call's connection opens while the last of this one's
        // closes.
        let joining = audio.count_open();
        audio.set_in_use(AudioDirection::Output, speakers());
        drop(leaving);

        assert_eq!(audio.state().output_in_use, Some(speakers()));
        drop(joining);
        assert_eq!(audio.state().output_in_use, None);
    }

    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    #[test]
    fn the_next_call_doesnt_start_with_the_last_ones_lost_sound() {
        let audio = Arc::new(EngineAudio::default());
        let leaving = audio.count_open();
        audio
            .playback
            .send_replace(Some("PipeWire stopped playing: gone".to_owned()));

        drop(leaving);

        assert_eq!(*audio.playback.borrow(), None);
    }

    #[test]
    fn a_device_isnt_in_use_with_no_connection_open() {
        let audio = Arc::new(EngineAudio::default());

        audio.set_in_use(AudioDirection::Input, speakers());

        assert_eq!(audio.state().input_in_use, None);
    }

    /// A track that keeps whether it was muted last.
    #[derive(Clone, Default)]
    struct FakeTrack(Arc<Mutex<Option<bool>>>);

    impl Mutable for FakeTrack {
        fn set_muted(&self, muted: bool) {
            *lock(&self.0) = Some(muted);
        }
    }

    impl FakeTrack {
        /// Whether it was muted last; `None` when it never was told.
        fn muted(&self) -> Option<bool> {
            *lock(&self.0)
        }
    }

    #[test]
    fn a_track_made_after_a_mute_starts_muted() {
        let mute = MicrophoneMute::<FakeTrack>::default();
        let track = FakeTrack::default();

        // Muted while macOS still asks for the microphone.
        mute.set_muted(true);
        mute.take_track(track.clone());

        assert_eq!(track.muted(), Some(true));
    }

    #[test]
    fn a_mute_reaches_a_track_that_isnt_published_yet() {
        let mute = MicrophoneMute::<FakeTrack>::default();
        let track = FakeTrack::default();
        mute.take_track(track.clone());
        assert_eq!(track.muted(), Some(false));

        mute.set_muted(true);
        assert_eq!(track.muted(), Some(true));
        mute.set_muted(false);
        assert_eq!(track.muted(), Some(false));
    }

    #[test]
    fn a_removal_a_closed_room_and_a_lost_signal_end_differently() {
        assert_eq!(media_end(DisconnectReason::ParticipantRemoved), MediaEnd::Removed);
        assert_eq!(media_end(DisconnectReason::RoomDeleted), MediaEnd::Closed);
        assert_eq!(media_end(DisconnectReason::RoomClosed), MediaEnd::Closed);
        assert_eq!(media_end(DisconnectReason::SignalClose), MediaEnd::Unreachable);
        assert_eq!(media_end(DisconnectReason::JoinFailure), MediaEnd::Unreachable);
        assert_eq!(media_end(DisconnectReason::UnknownReason), MediaEnd::Unreachable);
        assert_eq!(
            media_end(DisconnectReason::DuplicateIdentity),
            MediaEnd::JoinedElsewhere
        );
    }

    #[test]
    fn a_dropped_connection_and_its_return_are_events() {
        assert_eq!(media_event(&RoomEvent::Reconnecting), Some(MediaEvent::Reconnecting));
        assert_eq!(media_event(&RoomEvent::Reconnected), Some(MediaEvent::Reconnected));
    }

    #[test]
    fn a_disconnect_is_an_end_whatever_its_reason() {
        for reason in [
            DisconnectReason::ParticipantRemoved,
            DisconnectReason::ClientInitiated,
            DisconnectReason::UnknownReason,
        ] {
            assert_eq!(
                media_event(&RoomEvent::Disconnected { reason }),
                Some(MediaEvent::Ended(media_end(reason)))
            );
        }
    }

    #[test]
    fn what_people_in_the_room_do_is_no_event() {
        let changed = RoomEvent::ActiveSpeakersChanged { speakers: Vec::new() };
        assert_eq!(media_event(&changed), None);
    }

    #[test]
    fn a_backend_that_refuses_is_kept_in_its_own_words() {
        let refused = RoomError::Engine(EngineError::Signal(SignalError::TokenFormat));
        assert!(matches!(media_error(&refused), MediaError::Other { message: _ }));
        let failing = RoomError::Engine(EngineError::Signal(SignalError::Server(
            http::StatusCode::SERVICE_UNAVAILABLE,
            "draining".to_owned(),
        )));
        assert_eq!(
            media_error(&failing),
            MediaError::Other {
                message: "engine: signal failure: server error: 503 Service Unavailable - draining".to_owned()
            }
        );
        let silent = RoomError::Engine(EngineError::Signal(SignalError::Closed));
        assert_eq!(media_error(&silent), MediaError::Unreachable);
    }

    /// What becomes of one try to connect to the backend at `url`. It opens
    /// no audio output, which the machine running the tests may not have.
    async fn try_once(url: &str) -> Option<MediaError> {
        let mut options = room_options(None);
        options.join_retries = 0;
        connect_room(url, "token", options).await.err()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connect_that_reaches_nothing_is_unreachable() {
        assert_eq!(try_once("wss://nothing.invalid").await, Some(MediaError::Unreachable));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_backend_that_hangs_up_during_the_tls_handshake_is_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        assert_eq!(
            try_once(&format!("wss://127.0.0.1:{port}")).await,
            Some(MediaError::Unreachable)
        );
    }
}
