//! A call's media over `LiveKit`: connects to an SFU, plays what its
//! participants send through the call's audio of `loaf-codecs`, and
//! decrypts with the keys the core hands over.

/// The audio every connection of a call shares.
mod audio;
/// This device's camera on a connection.
mod camera;
/// The machine's audio devices and which a call uses.
mod devices;
/// The thread that decodes one received picture's frames.
mod picture_decoder;
/// The thread that encodes a track's pictures.
mod picture_encoder;
/// The pictures a connection carries, and their frames.
mod pictures;
/// This device's screen share on a connection.
mod share;
/// Who is speaking and muted, and `WebRTC`'s volume scales.
mod voices;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use core::future::poll_fn;
use core::mem;
use core::pin::pin;
use core::task::Poll;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use livekit::e2ee::key_provider::{KeyProvider, KeyProviderOptions};
use livekit::e2ee::manager::E2eeManager;
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::id::ParticipantIdentity;
use livekit::options::TrackPublishOptions;
use livekit::participant::LocalParticipant;
use livekit::rtc_engine::EngineError;
use livekit::track::{LocalAudioTrack, LocalTrack, RemoteAudioTrack, RemoteTrack, TrackKind, TrackSource};
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::native::frame_cryptor::KeyDerivationAlgorithm;
use livekit::{DisconnectReason, Room, RoomError, RoomEvent, RoomOptions};
use livekit_signaling::SignalError;
use loaf_codecs::audio::SAMPLE_RATE;
use loaf_core::calls::{
    AudioDevices, AudioDevicesError, AudioDirection, CameraChoice, CameraError, Cameras, DeviceChoice, PlayedVolume,
    ScreenSharing, ShareQuality, Volume,
};
use loaf_core::ports::media_engine::{
    CameraUnsent, DeviceNotUsed, MediaConnection, MediaEncryption, MediaEnd, MediaEngine, MediaError, MediaEvent,
    MediaVoice, MicrophoneError, ShareUnsent,
};
use rustls::crypto::aws_lc_rs;
use sync_wrapper::SyncWrapper;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::{broadcast, watch};

use self::audio::reader::TrackReader;
use self::audio::{AudioReport, ConnectionId, EngineAudio, OpenConnection};
use self::camera::{Camera, CameraStart, CameraTrack, begin_camera};
pub use self::picture_decoder::Wanted;
use self::pictures::ConnectionPictures;
pub use self::pictures::{PictureFrames, PictureSubscription};
use self::share::{ShareOver, ShareStart, ShareSwitch, StartedShare, start_share};
use self::voices::{Participant, track_volume};
use super::camera::list as list_cameras;
use super::device_access::{Access, GuardedDevice};
use super::screen_capture::SCREEN_SHARING;

/// How many of a sender's ratcheted keys are tried for a frame; Element
/// Call's value, which every sender in a call assumes.
const RATCHET_WINDOW: i32 = 10;

/// How many keys a sender's ring holds: every index a media key can have.
const KEY_RING_SIZE: i32 = 256;

/// The name `LiveKit` knows the microphone's track by.
const MICROPHONE_TRACK: &str = "microphone";

/// How many channels the microphone is sent in.
const MICROPHONE_CHANNELS: u32 = 1;

/// How much of the microphone `LiveKit` holds back: none, so each frame
/// is sent as it is captured.
const MICROPHONE_QUEUE_MS: u32 = 0;

/// `WebRTC`'s own processing of the microphone, all off: the call's audio
/// cleans the microphone before its frames get here.
const CLEANED_ALREADY: AudioSourceOptions = AudioSourceOptions {
    echo_cancellation: false,
    noise_suppression: false,
    auto_gain_control: false,
};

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
        let open = self.audio.open()?;
        let keys = (encryption == MediaEncryption::PerSender).then(build_key_provider);
        let (room, events) = connect_room(url, token, room_options(keys.as_ref())).await?;
        Ok(Box::new(LiveKitConnection {
            room,
            events,
            keys,
            devices_changed: self.audio.devices_changed(),
            audio_reports: open.reports(),
            open,
            readers: BTreeMap::new(),
            tracks_read: 0,
            publishing: None,
            mute: Arc::new(MicrophoneMute::default()),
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
        self.audio.audio_devices()
    }

    fn choose_input(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        self.audio.choose(AudioDirection::Input, choice)
    }

    fn choose_output(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        self.audio.choose(AudioDirection::Output, choice)
    }

    fn set_microphone_volume(&self, volume: Volume) {
        self.audio.set_microphone_volume(volume);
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
    /// Marked as changed each time the machine's devices change.
    devices_changed: watch::Receiver<()>,
    /// What the call's audio says as it runs.
    audio_reports: broadcast::Receiver<AudioReport>,
    /// Counts the connection as open, and holds the audio it shares.
    open: OpenConnection,
    /// The subscribed audio tracks being played, by their track's id.
    readers: BTreeMap<String, PlayedTrack>,
    /// How many audio tracks the connection has played.
    tracks_read: u32,
    /// The microphone being published; `None` while none is.
    publishing: Option<SyncWrapper<BoxFuture<'static, Result<(), MicrophoneError>>>>,
    /// Whether the microphone is muted, and its track once there is one.
    mute: Arc<MicrophoneMute>,
    /// What each sound of each identity is played at, when it was set.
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
    Devices,
    /// The call's audio said something.
    Audio(AudioReport),
    /// The microphone was published, or couldn't be.
    Published(Result<(), MicrophoneError>),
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
                Next::Devices => {
                    let fell_back = self.open.audio().follow_devices();
                    self.pending.extend(fell_back);
                    self.pending.push_back(MediaEvent::InputsChanged);
                }
                Next::Audio(report) => self.pending.push_back(match report {
                    AudioReport::CaptureStopped(unusable) => MediaEvent::MicrophoneNotSent(unusable.into()),
                    AudioReport::PlaybackStopped(stopped) => MediaEvent::PlaybackStopped(stopped),
                    AudioReport::PlaybackResumed => MediaEvent::PlaybackResumed,
                }),
                Next::Published(published) => {
                    self.publishing = None;
                    self.pending.push_back(match published {
                        Ok(()) => MediaEvent::MicrophoneSent,
                        Err(error) => MediaEvent::MicrophoneNotSent(error),
                    });
                }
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
        self.readers.clear();
        drop(self.open);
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
    fn play_at(&self, identity: &str, sound: Sound, volume: PlayedVolume) {
        lock(&self.volumes).insert((identity.to_owned(), sound), volume);
        for played in self.readers.values() {
            if played.identity == identity && played.sound == sound {
                played.reader.set_gain(track_gain(volume));
            }
        }
    }
    /// Plays `track`, the `sound` of the participant `identity`, at the
    /// volume set for it, until it is unsubscribed or the connection left.
    fn play(&mut self, track: &RemoteAudioTrack, sound: Sound, identity: &str) {
        let Some(mix) = self.open.audio().mix() else {
            return;
        };
        self.tracks_read = self.tracks_read.wrapping_add(1);
        let reader = TrackReader::start(track.rtc_track(), self.open.track_id(self.tracks_read), mix);
        if let Some(volume) = lock(&self.volumes).get(&(identity.to_owned(), sound)).copied() {
            reader.set_gain(track_gain(volume));
        }
        let played = PlayedTrack {
            identity: identity.to_owned(),
            sound,
            reader,
        };
        self.readers.insert(track.sid().as_str().to_owned(), played);
    }

    /// Waits for the room's next event, the next change of the machine's
    /// devices or of the chosen camera, the microphone being published, or
    /// the camera starting or stopping. Nothing is lost when this stops
    /// being awaited.
    async fn wait(&mut self) -> Next {
        let mut room = pin!(self.events.recv());
        let mut devices = pin!(self.devices_changed.changed());
        let mut reports = pin!(next_report(&mut self.audio_reports).fuse());
        // Fused: the engine, and with it the choice's changes, may be gone.
        let mut chosen = pin!(self.camera_choice.changed().fuse());
        let publishing = &mut self.publishing;
        let camera = &mut self.camera;
        let mut quality = pin!(self.share_quality.changed().fuse());
        let share = &mut self.share;
        poll_fn(|cx| {
            if let Poll::Ready(event) = room.as_mut().poll(cx) {
                return Poll::Ready(Next::Room(event.map(Box::new)));
            }
            // The engine, which the connection holds, keeps the sender.
            if devices.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Next::Devices);
            }
            if let Poll::Ready(Some(report)) = reports.as_mut().poll(cx) {
                return Poll::Ready(Next::Audio(report));
            }
            if let Some(publishing) = publishing
                && let Poll::Ready(published) = publishing.get_mut().as_mut().poll(cx)
            {
                return Poll::Ready(Next::Published(published));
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

    /// Whether the backend lacks a track of a share that is sent: its
    /// picture's, or its sound's where the share has sound.
    fn has_lost_share(&mut self) -> bool {
        let Share::On(shared) = &mut self.share else {
            return false;
        };
        let sources = shared.get_mut().sources();
        sources.iter().any(|source| !self.publishes(*source))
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
        if let RoomEvent::TrackSubscribed {
            track: RemoteTrack::Audio(track),
            publication,
            participant,
        } = event
        {
            self.play(track, Sound::of(publication.source()), participant.identity().as_str());
        }
        if let RoomEvent::TrackUnsubscribed {
            track: RemoteTrack::Audio(track),
            publication: _,
            participant: _,
        } = event
        {
            self.readers.remove(track.sid().as_str());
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

/// This device's microphone, yet to be published on a connection.
struct NewMicrophone {
    /// Publishes it.
    participant: LocalParticipant,
    /// Encrypts its frames, in an encrypted call.
    e2ee: E2eeManager,
    /// The audio that captures it.
    audio: Arc<EngineAudio>,
    /// The connection that publishes it.
    connection: ConnectionId,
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
            audio: Arc::clone(connection.open.audio()),
            connection: connection.open.id(),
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
    /// A microphone published before only has its capture started again.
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
        self.audio.capture()?;
        if self.mute.has_track() {
            // Published before: its capture had stopped, and runs again.
            return Ok(());
        }
        let source = NativeAudioSource::new(CLEANED_ALREADY, SAMPLE_RATE, MICROPHONE_CHANNELS, MICROPHONE_QUEUE_MS);
        let track = LocalAudioTrack::create_audio_track(MICROPHONE_TRACK, RtcAudioSource::Native(source.clone()));
        self.audio.send_microphone_to(self.connection, source);
        // Muted as it is asked to be now, before it is published, so it is
        // never live for a moment; a mute set from here on reaches it.
        self.mute.take_track(track.clone());
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            ..TrackPublishOptions::default()
        };
        let published = self.participant.publish_track(LocalTrack::Audio(track), options).await;
        if let Err(error) = published {
            self.mute.forget_track();
            self.audio.stop_sending_microphone_to(self.connection);
            return Err(MicrophoneError::NotTaken {
                message: error.to_string(),
            });
        }
        // LiveKit has made the track's encryption by now, at index 0.
        if let Some(index) = *lock(&self.own_key_index) {
            encrypt_with_key_at(&self.e2ee, &self.participant.identity(), index);
        }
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

    /// Makes `track` the microphone's, muted as the microphone is now.
    fn take_track(&self, track: Track) {
        let mut state = lock(&self.state);
        track.set_muted(state.muted);
        state.track = Some(track);
    }

    /// Whether the microphone has its track. One that has is published
    /// once, however often its capture stops and starts.
    fn has_track(&self) -> bool {
        lock(&self.state).track.is_some()
    }

    /// Lets go of the microphone's track, which the backend didn't take.
    fn forget_track(&self) {
        lock(&self.state).track = None;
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

/// An audio track of a participant that is played.
struct PlayedTrack {
    /// Whose it is.
    identity: String,
    /// Which of their sounds it is.
    sound: Sound,
    /// Reads it into what the call plays.
    reader: TrackReader,
}

/// `volume` as the gain a track is mixed at: 1 is as sent.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a volume of a few hundred percent at most, exact enough as an f32"
)]
fn track_gain(volume: PlayedVolume) -> f32 {
    track_volume(volume) as f32
}

/// What the call's audio says next; `None` once nothing can say
/// anything. Reports missed while the connection was busy are skipped.
async fn next_report(reports: &mut broadcast::Receiver<AudioReport>) -> Option<AudioReport> {
    loop {
        match reports.recv().await {
            Ok(report) => return Some(report),
            Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return None,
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

    use super::{MicrophoneMute, Mutable, connect_room, lock, media_end, media_error, media_event, room_options};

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
    fn a_microphone_with_a_track_needs_no_second_one() {
        let mute = MicrophoneMute::<FakeTrack>::default();
        assert!(!mute.has_track());

        mute.take_track(FakeTrack::default());

        assert!(mute.has_track());
    }

    #[test]
    fn a_track_the_backend_didnt_take_is_forgotten_and_no_longer_muted() {
        let mute = MicrophoneMute::<FakeTrack>::default();
        let track = FakeTrack::default();
        mute.take_track(track.clone());

        mute.forget_track();
        mute.set_muted(true);

        assert!(!mute.has_track());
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
