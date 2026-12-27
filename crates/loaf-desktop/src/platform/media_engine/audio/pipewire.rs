//! The call's audio through `PipeWire`: Loaf captures and cleans the
//! microphone, and mixes and plays every connection's sound itself.

/// Talks to `PipeWire`: its devices, and the streams Loaf captures and
/// plays through.
mod client;
/// What the microphone's sound goes through before it is sent.
mod pipeline;
/// The call's sound as Loaf plays it.
mod playback;

use alloc::sync::Arc;
use core::future::poll_fn;
use core::mem;
use core::pin::pin;
use core::sync::atomic::{AtomicU64, Ordering};
use core::task::Poll;
use std::collections::HashMap;
use std::sync::Mutex;

use futures_util::FutureExt as _;
use livekit::participant::LocalParticipant;
use livekit::track::{LocalAudioTrack, RemoteTrack};
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::{Room, RoomEvent};
use loaf_core::calls::{
    AudioDevices, AudioDevicesError, AudioDirection, DeviceChoice, DeviceName, MicrophoneProcessing, PlayedVolume,
    Volume,
};
use loaf_core::ports::media_engine::{DeviceNotUsed, MediaError, MediaEvent, MicrophoneError};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use self::client::{PipeWireError, StreamThread};
use self::pipeline::{Cleaner, FRAME_SAMPLES, FarEnd, Framer, SAMPLE_RATE};
use self::playback::{ConnectionId, Mix, Reader, StreamEvent, TrackKey, playback_health, supervise};
use super::{DeviceUnusable, EngineAudio};
use crate::messages;
use crate::platform::media_engine::voices::capture_gain;
use crate::platform::media_engine::{MICROPHONE_TRACK, MicrophoneMute, Sound, lock};

/// What the `PipeWire` backend keeps for every connection.
#[derive(Default)]
pub(super) struct Backend {
    /// Marked as changed each time another input is chosen while one is
    /// captured from.
    input_chosen: watch::Sender<()>,
    /// Marked as changed each time another output is chosen while the call
    /// is played.
    output_chosen: watch::Sender<()>,
    /// Every connection's sound, as it is played.
    mix: Arc<Mutex<Mix>>,
    /// The sound played, for the microphone's echo cancellers.
    far_end: Arc<Mutex<FarEnd>>,
    /// Why the call's sound isn't played; `None` while it is.
    playback: watch::Sender<Option<String>>,
    /// The number the next connection is told apart by.
    next_connection: AtomicU64,
    /// Keeps the call's sound played while a connection is open. Taken
    /// only with the engine's state locked.
    playing: Mutex<Option<JoinHandle<()>>>,
    /// Marked as changed each time the machine's devices change while a
    /// connection is open.
    devices_changed: watch::Sender<()>,
    /// Keeps the machine's devices watched while a connection is open.
    /// Taken only with the engine's state locked.
    watching: Mutex<Option<JoinHandle<()>>>,
    /// What the microphone's sound goes through; a capture reads it for
    /// each batch it sends.
    processing: Mutex<MicrophoneProcessing>,
    /// Held while a connection follows a change of the devices, so a
    /// device that went away or came back is reported once.
    following: Mutex<()>,
}

impl Backend {
    /// With the last connection closed, the call's sound isn't played, and
    /// the next call doesn't start with this one's lost sound.
    pub(super) fn last_closed(&self) {
        if let Some(playing) = lock(&self.playing).take() {
            playing.abort();
        }
        if let Some(watching) = lock(&self.watching).take() {
            watching.abort();
        }
        self.playback.send_replace(None);
    }
}

impl EngineAudio {
    /// The `PipeWire` node to capture from or play on for what was chosen
    /// for `direction`, or `None` to follow the system's default, which is
    /// then in use. The machine is asked with nothing locked.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached, or has no device of `direction`.
    fn chosen_device(&self, direction: AudioDirection) -> Result<Option<String>, DeviceUnusable> {
        let choice = self.state().choice(direction).clone();
        let devices = client::devices(direction).map_err(|error| DeviceUnusable::NotSwitched {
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
    fn play_connections(self: &Arc<Self>) -> Result<(), MediaError> {
        self.chosen_device(AudioDirection::Output)
            .map_err(|unusable| MediaError::NoAudioOutput {
                message: unusable.into_message(AudioDirection::Output),
            })?;
        // The state's lock first, as the last connection closing takes it.
        let _state = self.state();
        let mut playing = lock(&self.backend.playing);
        if playing.is_none() {
            let engine = Arc::clone(self);
            let start = move |stopped| {
                let target = engine
                    .chosen_device(AudioDirection::Output)
                    .map_err(|unusable| unusable.into_message(AudioDirection::Output))?;
                let (mix, far_end) = (Arc::clone(&engine.backend.mix), Arc::clone(&engine.backend.far_end));
                let fill = move |out: &mut [f32]| {
                    lock(&mix).fill(out);
                    lock(&far_end).played(out);
                };
                client::play(target, fill, stopped).map_err(|error| error.to_string())
            };
            let supervised = supervise(
                start,
                self.backend.output_chosen.subscribe(),
                playback_health(self.backend.playback.clone()),
            );
            *playing = Some(tokio::spawn(supervised));
        }
        let mut watching = lock(&self.backend.watching);
        if watching.is_none() {
            *watching = Some(tokio::spawn(watch_devices(self.backend.devices_changed.clone())));
        }
        Ok(())
    }

    /// Takes in a change of the machine's devices for each direction with a
    /// device in use, as [`EngineAudio::follow`] says. A capture or playback
    /// that moves starts anew on what is in use now.
    fn follow_devices(&self) -> Vec<MediaEvent> {
        let _following = lock(&self.backend.following);
        [AudioDirection::Input, AudioDirection::Output]
            .into_iter()
            .filter_map(|direction| {
                let list = || match client::devices(direction) {
                    Ok(devices) => Some(devices.list().clone()),
                    Err(error) => {
                        tracing::warn!(%error, ?direction, "couldn't list the devices after they changed");
                        None
                    }
                };
                let restart = |_: &_| {
                    match direction {
                        AudioDirection::Input => self.backend.input_chosen.send_replace(()),
                        AudioDirection::Output => self.backend.output_chosen.send_replace(()),
                    }
                    Ok(())
                };
                self.follow(direction, list, restart)
            })
            .collect()
    }

    /// The machine's inputs and outputs, as `PipeWire` lists them.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached.
    pub(in crate::platform::media_engine) fn audio_devices() -> Result<AudioDevices, AudioDevicesError> {
        let listed = |direction| {
            client::devices(direction)
                .map(|devices| devices.list().clone())
                .map_err(|error| AudioDevicesError {
                    text: error.to_string(),
                })
        };
        let (inputs, outputs) = (listed(AudioDirection::Input)?, listed(AudioDirection::Output)?);
        Ok(AudioDevices {
            inputs: inputs.devices(),
            default_input: inputs.default_name().map(DeviceName::from),
            outputs: outputs.devices(),
            default_output: outputs.default_name().map(DeviceName::from),
        })
    }

    /// Takes `choice` for `direction`. The connection capturing moves to an
    /// input when one is in use, and reports a failure itself; playback
    /// starts anew on an output while the call is played.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached, or has no such output.
    pub(in crate::platform::media_engine) fn choose(
        &self,
        direction: AudioDirection,
        choice: &DeviceChoice,
    ) -> Result<(), DeviceNotUsed> {
        self.state().choose(direction, choice);
        if self.state().in_use(direction).is_none() {
            return Ok(());
        }
        match direction {
            AudioDirection::Input => {
                self.backend.input_chosen.send_replace(());
            }
            AudioDirection::Output => {
                self.chosen_device(AudioDirection::Output)
                    .map_err(|unusable| DeviceNotUsed {
                        message: unusable.into_message(AudioDirection::Output),
                    })?;
                self.backend.output_chosen.send_replace(());
            }
        }
        Ok(())
    }

    /// Sends the microphone at `volume` from now on: a capture reads it for
    /// each batch it sends.
    pub(in crate::platform::media_engine) fn set_microphone_volume(&self, volume: Volume) {
        self.state().microphone_volume = volume;
    }

    /// Has the microphone's sound go through `processing` from now on.
    pub(in crate::platform::media_engine) fn set_microphone_processing(&self, processing: MicrophoneProcessing) {
        *lock(&self.backend.processing) = processing;
    }
}

/// The microphone captured through `PipeWire`, and where its sound goes.
struct PipeWireMicrophone {
    /// Takes the cleaned sound for the microphone's track.
    source: NativeAudioSource,
    /// The capture; dropping it stops it.
    capture: StreamThread,
}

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
fn capture_microphone(
    target: Option<String>,
    source: &NativeAudioSource,
    engine: &Arc<EngineAudio>,
    stopped: UnboundedSender<String>,
) -> Result<StreamThread, PipeWireError> {
    let (source, engine) = (source.clone(), Arc::clone(engine));
    let mut framer = Framer::default();
    let mut cleaner = Cleaner::new(Arc::clone(&engine.backend.far_end), *lock(&engine.backend.processing));
    let samples_per_channel = u32::try_from(FRAME_SAMPLES).unwrap_or(u32::MAX);
    client::capture(
        target,
        move |samples| {
            let gain = capture_gain(engine.state().microphone_volume);
            let processing = *lock(&engine.backend.processing);
            framer.push(samples, |frame| {
                let Some(sound) = cleaner.clean(frame, gain, processing) else {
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

impl<Track> MicrophoneMute<Track> {
    /// The microphone's track, which it no longer holds.
    fn release_track(&self) -> Option<Track> {
        lock(&self.state).track.take()
    }
}

/// Marks `devices_changed` each time the machine's devices change, for as
/// long as this runs, watching them again whenever the watch stops. A
/// watch that starts again after one stopped marks it too: what changed
/// meanwhile went untold.
async fn watch_devices(devices_changed: watch::Sender<()>) {
    let start = {
        let devices_changed = devices_changed.clone();
        move |stopped| {
            let devices_changed = devices_changed.clone();
            client::watch_devices(move || devices_changed.send_replace(()), stopped).map_err(|error| error.to_string())
        }
    };
    let mut missed = false;
    let report = move |event| match event {
        StreamEvent::Started => {
            if mem::take(&mut missed) {
                devices_changed.send_replace(());
            }
        }
        StreamEvent::Stopped(cause) | StreamEvent::NotStarted(cause) => {
            missed = true;
            tracing::warn!(cause, "PipeWire isn't telling when the machine's devices change");
        }
    };
    // Nothing chooses another watch: kept, so the watch isn't stopped.
    let (_kept, restart) = watch::channel(());
    supervise(start, restart, report).await;
}

/// What a connection's audio waits for.
pub(in crate::platform::media_engine) enum AudioNext {
    /// The call's sound stopped being played, or is played again.
    Playback,
    /// The machine's devices changed.
    Devices,
    /// `PipeWire` stopped capturing the microphone, for the reason it gives.
    MicrophoneStopped(String),
    /// Another input was chosen.
    InputChosen,
}

/// A connection's audio through `PipeWire`.
pub(in crate::platform::media_engine) struct ConnectionAudio {
    /// What the connection is told apart by in the mix.
    id: ConnectionId,
    /// Why the call's sound isn't played, as each change of it comes.
    playback: watch::Receiver<Option<String>>,
    /// What reads each subscribed audio track into the mix, by its id.
    readers: HashMap<String, Reader>,
    /// The microphone's capture, once it is published.
    microphone: Arc<Mutex<Option<PipeWireMicrophone>>>,
    /// Why `PipeWire` stopped capturing the microphone, as it says.
    microphone_stopped: UnboundedReceiver<String>,
    /// Where a capture tells why it stopped.
    microphone_stops: UnboundedSender<String>,
    /// Marked as changed each time another input is chosen.
    input_chosen: watch::Receiver<()>,
    /// Marked as changed each time the machine's devices change.
    devices_changed: watch::Receiver<()>,
    /// The audio every connection shares.
    engine: Arc<EngineAudio>,
}

impl ConnectionAudio {
    /// Plays the call's sound for a connection of `engine`, from now until
    /// the last connection closes.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioOutput`] when there is nothing to play on.
    pub(in crate::platform::media_engine) fn open(engine: &Arc<EngineAudio>) -> Result<Self, MediaError> {
        engine.play_connections()?;
        Ok(Self::new(engine))
    }

    /// The connection's audio, without starting the call's sound.
    fn new(engine: &Arc<EngineAudio>) -> Self {
        let (microphone_stops, microphone_stopped) = unbounded_channel();
        let mut playback = engine.backend.playback.subscribe();
        // One opened while the sound isn't played says so first.
        if playback.borrow().is_some() {
            playback.mark_changed();
        }
        Self {
            id: engine.backend.next_connection.fetch_add(1, Ordering::Relaxed),
            playback,
            readers: HashMap::new(),
            microphone: Arc::new(Mutex::new(None)),
            microphone_stopped,
            microphone_stops,
            input_chosen: engine.backend.input_chosen.subscribe(),
            devices_changed: engine.backend.devices_changed.subscribe(),
            engine: Arc::clone(engine),
        }
    }

    /// Has `sound` of the participant `identity` played at `volume`, now
    /// and whenever a track of it starts.
    pub(in crate::platform::media_engine) fn play_at(
        &self,
        _room: &Room,
        identity: &str,
        sound: Sound,
        volume: PlayedVolume,
    ) {
        lock(&self.engine.backend.mix).set_volume(identity, sound, volume);
    }

    /// Reads each audio track subscribed in `event` into the mix, and takes
    /// out each that `event` ends.
    pub(in crate::platform::media_engine) fn take_in(&mut self, event: &RoomEvent) {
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
            let mix = Arc::clone(&self.engine.backend.mix);
            let reader = Reader::start(track.rtc_track(), mix, key, identity, sound);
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

    /// Waits for the call's sound to stop or come back, for the machine's
    /// devices to change, for `PipeWire` to stop capturing the microphone,
    /// or for another input to be chosen.
    /// A capture that stops, or an input chosen, while the microphone's
    /// track is being published, as `publishing_idle` says it isn't, is
    /// taken once that is over. Nothing is lost when this stops being
    /// awaited.
    pub(in crate::platform::media_engine) async fn next(&mut self, publishing_idle: bool) -> AudioNext {
        // Fused: the engine, and with it the playback's changes, may be gone.
        let mut playback = pin!(self.playback.changed().fuse());
        // Fused: the engine, and with it the devices' changes, may be gone.
        let mut devices_changed = pin!(self.devices_changed.changed().fuse());
        let microphone_stopped = &mut self.microphone_stopped;
        // Fused: the engine, and with it the choice's changes, may be gone.
        let mut input_chosen = pin!(self.input_chosen.changed().fuse());
        poll_fn(|cx| {
            if matches!(playback.as_mut().poll(cx), Poll::Ready(Ok(()))) {
                return Poll::Ready(AudioNext::Playback);
            }
            if matches!(devices_changed.as_mut().poll(cx), Poll::Ready(Ok(()))) {
                return Poll::Ready(AudioNext::Devices);
            }
            // The connection keeps a sender.
            if publishing_idle && let Poll::Ready(Some(cause)) = microphone_stopped.poll_recv(cx) {
                return Poll::Ready(AudioNext::MicrophoneStopped(cause));
            }
            if publishing_idle && matches!(input_chosen.as_mut().poll(cx), Poll::Ready(Ok(()))) {
                return Poll::Ready(AudioNext::InputChosen);
            }
            Poll::Pending
        })
        .await
    }

    /// Takes in what `next` waited for, and what it means for the call.
    /// `participant` publishes the microphone, which `mute` holds.
    pub(in crate::platform::media_engine) async fn take_in_next(
        &mut self,
        next: AudioNext,
        participant: &LocalParticipant,
        mute: &MicrophoneMute,
    ) -> Vec<MediaEvent> {
        match next {
            AudioNext::Playback => {
                let lost = self.playback.borrow_and_update().clone();
                vec![match lost {
                    Some(message) => MediaEvent::PlaybackLost { message },
                    None => MediaEvent::PlaybackBack,
                }]
            }
            AudioNext::Devices => {
                let mut events = self.engine.follow_devices();
                events.push(MediaEvent::InputsChanged);
                events
            }
            AudioNext::MicrophoneStopped(cause) => {
                let message = messages::pipewire_stopped(&cause);
                let error = MicrophoneError::InputNotOpened { message };
                vec![self.give_up_microphone(error, participant, mute).await]
            }
            AudioNext::InputChosen => self.move_microphone(participant, mute).await.into_iter().collect(),
        }
    }

    /// Stops capturing the microphone and has `participant` take its track,
    /// which `mute` holds, down because of `error`; publishing it again
    /// starts anew. Returns what the core is told.
    async fn give_up_microphone(
        &self,
        error: MicrophoneError,
        participant: &LocalParticipant,
        mute: &MicrophoneMute,
    ) -> MediaEvent {
        lock(&self.microphone).take();
        if let Some(track) = mute.release_track()
            && let Err(error) = participant.unpublish_track(&track.sid()).await
        {
            tracing::warn!(%error, "the microphone's track couldn't be taken down");
        }
        MediaEvent::MicrophoneNotSent(error)
    }

    /// Moves the microphone's capture to the input that was chosen. With
    /// no capture there is nothing to move: the next one starts on the
    /// chosen input. Returns what the core is told when it can't move.
    async fn move_microphone(&self, participant: &LocalParticipant, mute: &MicrophoneMute) -> Option<MediaEvent> {
        let moved = {
            let mut microphone = lock(&self.microphone);
            // The old capture stops before the new one starts, so the two
            // never feed the source at once.
            let PipeWireMicrophone { source, capture } = microphone.take()?;
            drop(capture);
            self.engine
                .chosen_device(AudioDirection::Input)
                .map_err(MicrophoneError::from)
                .and_then(|target| {
                    let capture = capture_microphone(target, &source, &self.engine, self.microphone_stops.clone())?;
                    *microphone = Some(PipeWireMicrophone { source, capture });
                    Ok(())
                })
        };
        match moved {
            Ok(()) => None,
            Err(error) => Some(self.give_up_microphone(error, participant, mute).await),
        }
    }

    /// The microphone this connection is to publish.
    pub(in crate::platform::media_engine) fn microphone(&self) -> MicrophoneCapture {
        MicrophoneCapture {
            microphone: Arc::clone(&self.microphone),
            stops: self.microphone_stops.clone(),
            engine: Arc::clone(&self.engine),
        }
    }

    /// Stops the connection's audio: the microphone's capture, and its
    /// tracks in the mix.
    pub(in crate::platform::media_engine) fn close(self) {
        lock(&self.microphone).take();
    }
}

/// Captures the microphone through `PipeWire`.
pub(in crate::platform::media_engine) struct MicrophoneCapture {
    /// Holds its capture once it is published.
    microphone: Arc<Mutex<Option<PipeWireMicrophone>>>,
    /// Where its capture tells why it stopped.
    stops: UnboundedSender<String>,
    /// The input chosen and the volume set.
    engine: Arc<EngineAudio>,
}

impl MicrophoneCapture {
    /// Starts capturing the chosen input, cleaned and at the volume that
    /// was set, into the microphone's track.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached, has no input, or won't capture.
    pub(in crate::platform::media_engine) fn start(&self) -> Result<(LocalAudioTrack, Captured), MicrophoneError> {
        let target = self.engine.chosen_device(AudioDirection::Input)?;
        // Cleaned before it gets here: `WebRTC` leaves it as it is.
        let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 0);
        let capture = capture_microphone(target, &source, &self.engine, self.stops.clone())?;
        let track = LocalAudioTrack::create_audio_track(MICROPHONE_TRACK, RtcAudioSource::Native(source.clone()));
        let captured = Captured {
            microphone: Arc::clone(&self.microphone),
            captured: PipeWireMicrophone { source, capture },
        };
        Ok((track, captured))
    }
}

/// A started capture, kept once its track is published: dropped before,
/// it stops.
pub(in crate::platform::media_engine) struct Captured {
    /// Where the connection holds it.
    microphone: Arc<Mutex<Option<PipeWireMicrophone>>>,
    /// The capture.
    captured: PipeWireMicrophone,
}

impl Captured {
    /// Has the connection hold the capture.
    pub(in crate::platform::media_engine) fn keep(self) {
        lock(&self.microphone).replace(self.captured);
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use core::time::Duration;

    use loaf_core::calls::{AudioDirection, DeviceChoice, DeviceName};
    use tokio::time::timeout;

    use super::super::devices::InUse;
    use super::{AudioNext, ConnectionAudio, EngineAudio};

    #[tokio::test(start_paused = true)]
    async fn an_input_chosen_while_the_microphone_is_published_is_taken_once_published() {
        let audio = Arc::new(EngineAudio::default());
        let _open = audio.count_open();
        audio.set_in_use(
            AudioDirection::Input,
            InUse {
                choice: DeviceChoice::SystemDefault,
                name: "built-in".to_owned(),
            },
        );
        let mut connection = ConnectionAudio::new(&audio);
        audio
            .choose(AudioDirection::Input, &DeviceChoice::Device(DeviceName::from("other")))
            .unwrap();

        let while_publishing = timeout(Duration::from_secs(1), connection.next(false)).await;
        let once_published = timeout(Duration::from_secs(1), connection.next(true)).await;

        assert!(while_publishing.is_err());
        assert!(matches!(once_published, Ok(AudioNext::InputChosen)));
    }

    #[test]
    fn the_next_call_doesnt_start_with_the_last_ones_lost_sound() {
        let audio = Arc::new(EngineAudio::default());
        let leaving = audio.count_open();
        audio
            .backend
            .playback
            .send_replace(Some("PipeWire stopped playing: gone".to_owned()));

        drop(leaving);

        assert_eq!(*audio.backend.playback.borrow(), None);
    }
}
