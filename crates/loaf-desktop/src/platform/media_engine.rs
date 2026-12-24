//! A call's media over `LiveKit`: connects to an SFU, plays what its
//! participants send through `WebRTC`'s own audio device, and decrypts with
//! the keys the core hands over.

/// The machine's audio devices and which a call uses.
mod devices;
/// Who is speaking and muted, and `WebRTC`'s volume scales.
mod voices;

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::future::pending;
use core::pin::pin;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::future::{BoxFuture, Either, select};
use livekit::e2ee::key_provider::{KeyProvider, KeyProviderOptions};
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::id::ParticipantIdentity;
use livekit::options::TrackPublishOptions;
use livekit::participant::{LocalParticipant, RemoteParticipant};
use livekit::rtc_engine::EngineError;
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::track::{LocalAudioTrack, LocalTrack, RemoteTrack, TrackKind, TrackSource};
use livekit::webrtc::native::frame_cryptor::KeyDerivationAlgorithm;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use livekit::{DisconnectReason, PlatformAudio, Room, RoomError, RoomEvent, RoomOptions};
use livekit_signaling::SignalError;
use loaf_core::calls::{AudioDevices, AudioDirection, DeviceChoice, PlayedVolume, Volume};
use loaf_core::ports::media_engine::{MediaConnection, MediaEnd, MediaEngine, MediaError, MediaEvent, MediaVoice};
use rustls::crypto::aws_lc_rs;
use sync_wrapper::SyncWrapper;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;

use self::devices::{DeviceChange, InUse, Listed};
use self::voices::{Participant, capture_gain, track_volume};
use super::microphone_access::{MicrophoneAccess, microphone_access, request_microphone_access};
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
}

/// The audio every connection shares: what was chosen, and what `WebRTC`'s
/// one audio device uses while a connection is open.
#[derive(Default)]
struct EngineAudio {
    /// What was chosen and what is in use.
    state: Mutex<AudioState>,
    /// Counts up each time the machine's devices change.
    devices_changed: watch::Sender<u64>,
    /// How many connections are open.
    open: AtomicUsize,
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

impl OpenConnection {
    /// Counts one more open connection of `audio`.
    fn new(audio: &Arc<EngineAudio>) -> Self {
        audio.open.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(audio))
    }
}

impl Drop for OpenConnection {
    /// With the last connection closed, `WebRTC`'s audio device is off and
    /// nothing is in use.
    fn drop(&mut self) {
        if self.0.open.fetch_sub(1, Ordering::SeqCst) == 1 {
            let mut state = self.0.state();
            state.input_in_use = None;
            state.output_in_use = None;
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
    fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst) > 0
    }

    /// Captures from or plays on what was chosen for `direction`, or the
    /// system's default when the machine doesn't have it.
    ///
    /// # Errors
    ///
    /// The machine has no such device, or `WebRTC` couldn't switch to it.
    fn use_chosen(&self, audio: &PlatformAudio, direction: AudioDirection) -> Result<(), MediaError> {
        let mut state = self.state();
        let list = list_devices(audio, direction);
        let Some(selected) = list.select(state.choice(direction)) else {
            return Err(device_error(direction, messages::no_device_found(direction)));
        };
        switch_device(audio, direction, selected.index)?;
        *state.in_use(direction) = Some(selected.in_use);
        Ok(())
    }

    /// Sends the microphone at the volume that was set.
    fn apply_microphone_volume(&self) {
        let gain = capture_gain(self.state().microphone_volume);
        if !LkRuntime::instance().pc_factory().set_capture_gain(gain) {
            tracing::warn!("WebRTC has no audio processing to set the microphone's volume with");
        }
    }

    /// Takes in a change of the machine's devices: moves to the system's
    /// default where the device in use went away or the default is another
    /// now, and reports each device that went away.
    fn follow_devices(&self, audio: &PlatformAudio) -> Vec<MediaEvent> {
        let mut state = self.state();
        let mut events = Vec::new();
        for direction in [AudioDirection::Input, AudioDirection::Output] {
            let Some(in_use) = state.in_use(direction).clone() else {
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
            if let Err(error) = switch_device(audio, direction, default.index) {
                tracing::warn!(%error, ?direction, "couldn't move to the system's default device");
                continue;
            }
            if let DeviceChange::FellBack { gone, now } = change {
                events.push(MediaEvent::DeviceFellBack { direction, gone, now });
            }
            *state.in_use(direction) = Some(default.in_use);
        }
        events
    }
}

/// The inputs or the outputs `WebRTC` lists now.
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
fn switch_device(audio: &PlatformAudio, direction: AudioDirection, index: usize) -> Result<(), MediaError> {
    let switched = match direction {
        AudioDirection::Input => audio.switch_recording_device_by_index(index),
        AudioDirection::Output => audio.switch_playout_device_by_index(index),
    };
    switched.map_err(|error| device_error(direction, error.to_string()))
}

/// Why the audio of `direction` can't be used, in `message`.
const fn device_error(direction: AudioDirection, message: String) -> MediaError {
    match direction {
        AudioDirection::Input => MediaError::NoAudioInput { message },
        AudioDirection::Output => MediaError::NoAudioOutput { message },
    }
}

#[async_trait]
impl MediaEngine for LiveKitEngine {
    async fn connect(&self, url: &str, token: &str, encrypted: bool) -> Result<Box<dyn MediaConnection>, MediaError> {
        let keys = encrypted.then(build_key_provider);
        let mut options = RoomOptions::default();
        options.encryption = keys.clone().map(|key_provider| E2eeOptions {
            encryption_type: EncryptionType::Gcm,
            key_provider,
        });
        choose_tls_backend();
        let (room, events) = Room::connect(url, token, options)
            .await
            .map_err(|error| media_error(&error))?;
        let audio = match self.open_audio_output() {
            Ok(audio) => audio,
            Err(error) => {
                close(&room).await;
                return Err(error);
            }
        };
        Ok(Box::new(LiveKitConnection {
            room,
            events,
            keys,
            audio,
            devices_changed: self.audio.devices_changed.subscribe(),
            open: OpenConnection::new(&self.audio),
            microphone: None,
            publishing: None,
            mute: Arc::new(MicrophoneMute::default()),
            volumes: Mutex::new(HashMap::new()),
            own_key_index: Mutex::new(None),
            voices: Vec::new(),
            pending: VecDeque::new(),
        }))
    }

    fn audio_devices(&self) -> Result<AudioDevices, MediaError> {
        let audio = PlatformAudio::new().map_err(|error| MediaError::Other {
            message: error.to_string(),
        })?;
        let inputs = list_devices(&audio, AudioDirection::Input);
        let outputs = list_devices(&audio, AudioDirection::Output);
        Ok(AudioDevices {
            inputs: inputs.devices(),
            default_input: inputs.default_name().map(str::to_owned),
            outputs: outputs.devices(),
            default_output: outputs.default_name().map(str::to_owned),
        })
    }

    fn choose_input(&self, choice: &DeviceChoice) -> Result<(), MediaError> {
        self.audio.state().input = choice.clone();
        self.use_chosen_if_in_use(AudioDirection::Input)
    }

    fn choose_output(&self, choice: &DeviceChoice) -> Result<(), MediaError> {
        self.audio.state().output = choice.clone();
        self.use_chosen_if_in_use(AudioDirection::Output)
    }

    fn set_microphone_volume(&self, volume: Volume) {
        self.audio.state().microphone_volume = volume;
        // With no connection open there is no audio processing to set it
        // on; publishing the microphone sets it.
        if self.audio.is_open() {
            self.audio.apply_microphone_volume();
        }
    }
}

impl LiveKitEngine {
    /// Turns `WebRTC`'s audio device on, which plays every subscribed track
    /// on the chosen output; `LiveKit` turns it off with the last one
    /// dropped. The machine's device changes are watched from here on.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioOutput`] when the device can't be initialised, or
    /// lists no output.
    fn open_audio_output(&self) -> Result<PlatformAudio, MediaError> {
        let audio = PlatformAudio::new().map_err(|error| MediaError::NoAudioOutput {
            message: error.to_string(),
        })?;
        self.audio.use_chosen(&audio, AudioDirection::Output)?;
        let devices_changed = self.audio.devices_changed.clone();
        // Called on one of the system's audio threads, which must not be
        // made to wait: the connections read the devices on their own.
        LkRuntime::instance().pc_factory().set_devices_updated_handler(move || {
            devices_changed.send_modify(|changes| *changes = changes.wrapping_add(1));
        });
        Ok(audio)
    }

    /// Moves to what was chosen for `direction` when a device of that
    /// direction is in use; one chosen while none is, is used from the next
    /// call on.
    ///
    /// # Errors
    ///
    /// `WebRTC` couldn't switch to it.
    fn use_chosen_if_in_use(&self, direction: AudioDirection) -> Result<(), MediaError> {
        if self.audio.state().in_use(direction).is_none() {
            return Ok(());
        }
        let audio = PlatformAudio::new().map_err(|error| device_error(direction, error.to_string()))?;
        self.audio.use_chosen(&audio, direction)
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
    audio: PlatformAudio,
    /// Changes each time the machine's devices do.
    devices_changed: watch::Receiver<u64>,
    /// Counts the connection as open, and holds the audio it shares.
    open: OpenConnection,
    /// The published microphone; `None` before it is published.
    microphone: Option<LocalAudioTrack>,
    /// The microphone being published; `None` while none is.
    publishing: Option<SyncWrapper<BoxFuture<'static, Result<LocalAudioTrack, MediaError>>>>,
    /// Whether the microphone is muted, and its track once there is one.
    mute: Arc<MicrophoneMute>,
    /// What each identity is played at, when it was set.
    volumes: Mutex<HashMap<String, PlayedVolume>>,
    /// Which of this device's keys its frames are encrypted with, once one
    /// was set.
    own_key_index: Mutex<Option<u8>>,
    /// The voices as last reported.
    voices: Vec<MediaVoice>,
    /// The events yet to be reported, oldest first.
    pending: VecDeque<MediaEvent>,
}

/// What a connection waits for next.
enum Next {
    /// Something happened to the room; `None` once it is gone.
    Room(Option<Box<RoomEvent>>),
    /// The machine's devices changed.
    Devices,
    /// The microphone was published, or couldn't be.
    Published(Result<LocalAudioTrack, MediaError>),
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
            self.encrypt_with_own_key();
        }
    }

    fn publish_microphone(&mut self, muted: bool) {
        self.mute.set(muted);
        // One still being published is muted as asked from when its track
        // is made.
        if self.publishing.is_none() {
            let publishing = publish_microphone(
                self.room.local_participant(),
                self.audio.clone(),
                Arc::clone(&self.open.0),
                self.microphone.clone(),
                Arc::clone(&self.mute),
            );
            self.publishing = Some(SyncWrapper::new(publishing.boxed()));
        }
    }

    fn set_muted(&self, muted: bool) {
        self.mute.set(muted);
    }

    fn set_volume(&self, identity: &str, volume: PlayedVolume) {
        lock(&self.volumes).insert(identity.to_owned(), volume);
        let participants = self.room.remote_participants();
        if let Some(participant) = participants.get(&ParticipantIdentity(identity.to_owned())) {
            play_at(participant, volume);
        }
    }

    async fn next_event(&mut self) -> Option<MediaEvent> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Some(event);
            }
            match self.wait().await {
                Next::Room(event) => {
                    let event = event?;
                    if let RoomEvent::Disconnected { reason } = *event {
                        // Our own disconnect is no event of the connection's.
                        return (reason != DisconnectReason::ClientInitiated)
                            .then(|| MediaEvent::Ended(media_end(reason)));
                    }
                    self.take_in(&event);
                }
                Next::Devices => {
                    let fell_back = self.open.0.follow_devices(&self.audio);
                    self.pending.extend(fell_back);
                    self.pending.push_back(MediaEvent::InputsChanged);
                }
                Next::Published(published) => {
                    self.publishing = None;
                    self.pending.push_back(match published {
                        Ok(track) => {
                            self.microphone = Some(track);
                            MediaEvent::MicrophoneSent
                        }
                        Err(error) => MediaEvent::MicrophoneNotSent(error),
                    });
                }
            }
        }
    }

    async fn disconnect(self: Box<Self>) {
        // LiveKit can take a while to close a room; its audio stops now.
        drop(self.audio);
        close(&self.room).await;
    }
}

impl LiveKitConnection {
    /// Waits for the room's next event, the next change of the machine's
    /// devices, or the microphone being published. Nothing is lost when
    /// this stops being awaited.
    async fn wait(&mut self) -> Next {
        let room = pin!(self.events.recv());
        let devices = pin!(self.devices_changed.changed());
        let published = pin!(async {
            match &mut self.publishing {
                Some(publishing) => publishing.get_mut().await,
                None => pending().await,
            }
        });
        match select(select(room, devices), published).await {
            Either::Left((Either::Left((event, _)), _)) => Next::Room(event.map(Box::new)),
            // The engine, which the connection holds, keeps the sender.
            Either::Left((Either::Right((_, _)), _)) => Next::Devices,
            Either::Right((outcome, _)) => Next::Published(outcome),
        }
    }

    /// Takes in something that happened to the room: queues what the core
    /// is told of it, and plays a newly subscribed track at its sender's
    /// volume.
    fn take_in(&mut self, event: &RoomEvent) {
        if matches!(event, RoomEvent::Reconnecting) {
            self.pending.push_back(MediaEvent::Reconnecting);
        }
        if matches!(event, RoomEvent::Reconnected) {
            self.pending.push_back(MediaEvent::Reconnected);
        }
        if let RoomEvent::TrackSubscribed {
            track: _,
            publication: _,
            participant,
        } = event
        {
            let volume = lock(&self.volumes).get(participant.identity().as_str()).copied();
            if let Some(volume) = volume {
                play_at(participant, volume);
            }
        }
        if matches!(
            event,
            RoomEvent::LocalTrackPublished {
                publication: _,
                track: _,
                participant: _
            }
        ) {
            // The track's encryption starts at index 0.
            self.encrypt_with_own_key();
        }
        let voices = voices_in(&self.room);
        if voices != self.voices {
            self.voices.clone_from(&voices);
            self.pending.push_back(MediaEvent::Voices(voices));
        }
    }

    /// Encrypts this device's frames with the key at the index set last.
    fn encrypt_with_own_key(&self) {
        let Some(index) = *lock(&self.own_key_index) else {
            return;
        };
        let own = self.room.local_participant().identity();
        let cryptors = self.room.e2ee_manager().frame_cryptors();
        cryptors
            .iter()
            .filter(|((identity, _), _)| *identity == own)
            .for_each(|(_, cryptor)| cryptor.set_key_index(i32::from(index)));
    }
}

/// Publishes this device's microphone through `participant`, muted as
/// `mute` says when its track is made, captured from the input `engine` has chosen at the volume it has
/// set; `published` is the track when it is published already, which is
/// then captured anew. macOS is asked for the microphone first when it
/// hasn't been, and this waits for the person's answer.
///
/// # Errors
///
/// [`MediaError::MicrophoneRefused`] when the operating system refuses the
/// microphone; [`MediaError::NoAudioInput`] when the machine has no input
/// or it can't be opened; [`MediaError::Other`] when the backend refuses
/// the track.
async fn publish_microphone(
    participant: LocalParticipant,
    audio: PlatformAudio,
    engine: Arc<EngineAudio>,
    published: Option<LocalAudioTrack>,
    mute: Arc<MicrophoneMute>,
) -> Result<LocalAudioTrack, MediaError> {
    let access = match microphone_access() {
        MicrophoneAccess::NotAsked => request_microphone_access().await,
        known @ (MicrophoneAccess::Allowed | MicrophoneAccess::Refused) => known,
    };
    if access != MicrophoneAccess::Allowed {
        return Err(MediaError::MicrophoneRefused);
    }
    // Capture starts only now, so nothing is recorded before macOS allows it.
    engine.use_chosen(&audio, AudioDirection::Input)?;
    engine.apply_microphone_volume();
    if let Some(track) = published {
        return Ok(track);
    }
    let track = LocalAudioTrack::create_audio_track(MICROPHONE_TRACK, audio.rtc_source());
    // Muted as it is asked to be now, before it is published, so it is
    // never live for a moment; a mute set from here on reaches it.
    mute.follow(track.clone());
    let options = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..TrackPublishOptions::default()
    };
    participant
        .publish_track(LocalTrack::Audio(track.clone()), options)
        .await
        .map_err(|error| MediaError::Other {
            message: error.to_string(),
        })?;
    Ok(track)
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
    /// Whether it is muted, and the track that follows that.
    state: Mutex<(bool, Option<Track>)>,
}

impl<Track> Default for MicrophoneMute<Track> {
    fn default() -> Self {
        Self {
            state: Mutex::new((false, None)),
        }
    }
}

impl<Track: Mutable> MicrophoneMute<Track> {
    /// Mutes or unmutes the microphone: its track now when there is one,
    /// and one made later as it is made.
    fn set(&self, muted: bool) {
        let mut state = lock(&self.state);
        state.0 = muted;
        if let Some(track) = &state.1 {
            track.set_muted(muted);
        }
    }

    /// Makes `track` the microphone's, muted as the microphone is now.
    fn follow(&self, track: Track) {
        let mut state = lock(&self.state);
        track.set_muted(state.0);
        state.1 = Some(track);
    }
}

/// Plays every audio track of `participant` that is subscribed at `volume`.
fn play_at(participant: &RemoteParticipant, volume: PlayedVolume) {
    for publication in participant.track_publications().into_values() {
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
    match error {
        RoomError::Engine(
            EngineError::Connection(_)
            | EngineError::Signal(SignalError::Connection(_) | SignalError::Timeout(_) | SignalError::Closed),
        ) => MediaError::Unreachable,
        other @ (RoomError::Engine(_)
        | RoomError::Internal(_)
        | RoomError::Rtc(_)
        | RoomError::TrackAlreadyPublished
        | RoomError::AlreadyClosed
        | RoomError::Request { reason: _, message: _ }) => MediaError::Other {
            message: other.to_string(),
        },
    }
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

    use super::{LiveKitEngine, MicrophoneMute, Mutable, lock, media_end, media_error};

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
        mute.set(true);
        mute.follow(track.clone());

        assert_eq!(track.muted(), Some(true));
    }

    #[test]
    fn a_mute_reaches_a_track_that_isnt_published_yet() {
        let mute = MicrophoneMute::<FakeTrack>::default();
        let track = FakeTrack::default();
        mute.follow(track.clone());
        assert_eq!(track.muted(), Some(false));

        mute.set(true);
        assert_eq!(track.muted(), Some(true));
        mute.set(false);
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
        let outcome = LiveKitEngine::default()
            .connect("wss://nothing.invalid", "token", false)
            .await;
        assert_eq!(outcome.err(), Some(MediaError::Unreachable));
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
        let outcome = LiveKitEngine::default()
            .connect(&format!("wss://127.0.0.1:{port}"), "token", false)
            .await;
        assert_eq!(outcome.err(), Some(MediaError::Unreachable));
    }
}
