//! The call's audio through `WebRTC`'s own audio device: it captures the
//! chosen input, plays every subscribed track on the chosen output, and
//! tells when the machine's devices change.

use alloc::sync::Arc;
use core::future::{Ready, ready};
use std::collections::HashMap;
use std::sync::Mutex;

use livekit::PlatformAudio;
use livekit::id::ParticipantIdentity;
use livekit::participant::{LocalParticipant, RemoteParticipant};
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::track::{LocalAudioTrack, RemoteTrack};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use livekit::{Room, RoomEvent};
use loaf_core::calls::{
    AudioDevices, AudioDevicesError, AudioDirection, DeviceChoice, DeviceName, PlayedVolume, Volume,
};
use loaf_core::ports::media_engine::{DeviceNotUsed, MediaError, MediaEvent, MicrophoneError};
use tokio::sync::watch;

use super::devices::{DeviceChange, Listed};
use super::{DeviceUnusable, EngineAudio};
use crate::platform::media_engine::voices::capture_gain;
use crate::platform::media_engine::{MICROPHONE_TRACK, MicrophoneMute, Sound, lock};

/// What `WebRTC`'s audio device keeps for every connection.
#[derive(Default)]
pub(super) struct Backend {
    /// Marked as changed each time the machine's devices change.
    devices_changed: watch::Sender<()>,
    /// Held while `WebRTC` is told who watches the machine's devices, which
    /// it takes from one caller at a time.
    watching: Mutex<()>,
}

impl Backend {
    /// With the last connection closed, `LiveKit` turns the device off by
    /// itself.
    #[expect(
        clippy::unused_self,
        reason = "called as the PipeWire backend's, which stops its playback"
    )]
    pub(super) const fn last_closed(&self) {}
}

impl EngineAudio {
    /// Whether a connection is open, and so `WebRTC`'s audio device on.
    fn is_open(&self) -> bool {
        self.state().open > 0
    }

    /// Captures from or plays on what was chosen for `direction`, or the
    /// system's default when the machine doesn't have it. The machine is
    /// asked with nothing locked, since it can take a while to answer.
    ///
    /// # Errors
    ///
    /// The machine has no such device, or `WebRTC` couldn't switch to it.
    fn use_chosen(&self, audio: &PlatformAudio, direction: AudioDirection) -> Result<(), DeviceUnusable> {
        let choice = self.state().choice(direction).clone();
        let list = list_devices(audio, direction);
        let selected = list.select(&choice).ok_or(DeviceUnusable::NoDevice)?;
        switch_device(audio, direction, selected.index)?;
        self.set_in_use(direction, selected.in_use);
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
    /// now, and reports each device that went away. The machine is asked
    /// with nothing locked.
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

    /// The machine's inputs and outputs, as `WebRTC` lists them.
    ///
    /// # Errors
    ///
    /// `WebRTC`'s audio device can't be initialised.
    pub(in crate::platform::media_engine) fn audio_devices() -> Result<AudioDevices, AudioDevicesError> {
        let audio = PlatformAudio::new().map_err(|error| AudioDevicesError {
            text: error.to_string(),
        })?;
        let inputs = list_devices(&audio, AudioDirection::Input);
        let outputs = list_devices(&audio, AudioDirection::Output);
        Ok(AudioDevices {
            inputs: inputs.devices(),
            default_input: inputs.default_name().map(DeviceName::from),
            outputs: outputs.devices(),
            default_output: outputs.default_name().map(DeviceName::from),
        })
    }

    /// Takes `choice` for `direction`, and moves to it when a device of that
    /// direction is in use; one chosen while none is, is used from the next
    /// call on.
    ///
    /// # Errors
    ///
    /// `WebRTC` couldn't switch to it.
    pub(in crate::platform::media_engine) fn choose(
        &self,
        direction: AudioDirection,
        choice: &DeviceChoice,
    ) -> Result<(), DeviceNotUsed> {
        self.state().choose(direction, choice);
        if self.state().in_use(direction).is_none() {
            return Ok(());
        }
        let audio = PlatformAudio::new().map_err(|error| DeviceNotUsed {
            message: error.to_string(),
        })?;
        self.use_chosen(&audio, direction).map_err(|unusable| DeviceNotUsed {
            message: unusable.into_message(direction),
        })
    }

    /// Sends the microphone at `volume` from now on.
    pub(in crate::platform::media_engine) fn set_microphone_volume(&self, volume: Volume) {
        self.state().microphone_volume = volume;
        // With no connection open there is no audio processing to set it
        // on; publishing the microphone sets it.
        if self.is_open() {
            self.apply_microphone_volume();
        }
    }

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
        self.use_chosen(&audio, AudioDirection::Output)
            .map_err(|unusable| MediaError::NoAudioOutput {
                message: unusable.into_message(AudioDirection::Output),
            })?;
        let devices_changed = self.backend.devices_changed.clone();
        // LiveKit makes WebRTC anew once every connection has closed, so
        // each connection sets the handler, one at a time.
        let _one_at_a_time = lock(&self.backend.watching);
        // Called on one of the system's audio threads, which must not be
        // made to wait: the connections read the devices on their own.
        LkRuntime::instance().pc_factory().set_devices_updated_handler(move || {
            devices_changed.send_replace(());
        });
        Ok(audio)
    }
}

/// The directions whose devices `WebRTC` captures from or plays on, and
/// so follows as the machine's devices change.
const FOLLOWED_DIRECTIONS: [AudioDirection; 2] = [AudioDirection::Input, AudioDirection::Output];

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
fn switch_device(audio: &PlatformAudio, direction: AudioDirection, index: usize) -> Result<(), DeviceUnusable> {
    let switched = match direction {
        AudioDirection::Input => audio.switch_recording_device_by_index(index),
        AudioDirection::Output => audio.switch_playout_device_by_index(index),
    };
    switched.map_err(|error| DeviceUnusable::NotSwitched {
        message: error.to_string(),
    })
}

/// `volume` on the scale `WebRTC` plays a track at: 1 is as sent.
#[expect(clippy::float_arithmetic, reason = "WebRTC takes a track's volume as a float")]
fn track_volume(volume: PlayedVolume) -> f64 {
    f64::from(volume.percent()) / 100.0
}

/// Plays every audio track of `participant` that is subscribed and is
/// their `sound` at `volume`.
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

/// What a connection's audio waits for.
#[derive(Clone, Copy)]
pub(in crate::platform::media_engine) enum AudioNext {
    /// The machine's devices changed.
    Devices,
}

/// A connection's audio through `WebRTC`'s audio device.
pub(in crate::platform::media_engine) struct ConnectionAudio {
    /// Keeps `WebRTC`'s audio device on until the connection is left.
    audio: PlatformAudio,
    /// Marked as changed each time the machine's devices change.
    devices_changed: watch::Receiver<()>,
    /// What each sound of each identity is played at, when it was set.
    volumes: Mutex<HashMap<(String, Sound), PlayedVolume>>,
    /// The audio every connection shares.
    engine: Arc<EngineAudio>,
}

impl ConnectionAudio {
    /// Turns `WebRTC`'s audio device on for a connection of `engine`.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioOutput`] when there is nothing to play on.
    pub(in crate::platform::media_engine) fn open(engine: &Arc<EngineAudio>) -> Result<Self, MediaError> {
        Ok(Self {
            audio: engine.open_audio_output()?,
            devices_changed: engine.backend.devices_changed.subscribe(),
            volumes: Mutex::new(HashMap::new()),
            engine: Arc::clone(engine),
        })
    }

    /// Has `sound` of the participant `identity` in `room` played at
    /// `volume`, now and whenever a track of it starts.
    pub(in crate::platform::media_engine) fn play_at(
        &self,
        room: &Room,
        identity: &str,
        sound: Sound,
        volume: PlayedVolume,
    ) {
        lock(&self.volumes).insert((identity.to_owned(), sound), volume);
        let participants = room.remote_participants();
        if let Some(participant) = participants.get(&ParticipantIdentity(identity.to_owned())) {
            play_at(participant, sound, volume);
        }
    }

    /// Plays a newly subscribed track at its sender's volume.
    pub(in crate::platform::media_engine) fn take_in(&self, event: &RoomEvent) {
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
    }

    /// Waits for the machine's devices to change. Nothing is lost when this
    /// stops being awaited.
    pub(in crate::platform::media_engine) async fn next(&mut self, _publishing_idle: bool) -> AudioNext {
        // The engine, which the connection holds, keeps the sender.
        let _changed = self.devices_changed.changed().await;
        AudioNext::Devices
    }

    /// Takes in what `next` waited for, and what it means for the call.
    /// Awaited as the `PipeWire` backend's is, which takes a track down.
    pub(in crate::platform::media_engine) fn take_in_next(
        &mut self,
        next: AudioNext,
        _participant: &LocalParticipant,
        _mute: &MicrophoneMute,
    ) -> Ready<Vec<MediaEvent>> {
        match next {
            AudioNext::Devices => {
                let mut events = self.engine.follow_devices(&self.audio);
                events.push(MediaEvent::InputsChanged);
                ready(events)
            }
        }
    }

    /// The microphone this connection is to publish.
    pub(in crate::platform::media_engine) fn microphone(&self) -> MicrophoneCapture {
        MicrophoneCapture {
            audio: self.audio.clone(),
            engine: Arc::clone(&self.engine),
        }
    }

    /// Stops the connection's audio.
    pub(in crate::platform::media_engine) fn close(self) {
        drop(self);
    }
}

/// Captures the microphone through `WebRTC`'s audio device.
pub(in crate::platform::media_engine) struct MicrophoneCapture {
    /// Captures it.
    audio: PlatformAudio,
    /// The input chosen and the volume set.
    engine: Arc<EngineAudio>,
}

impl MicrophoneCapture {
    /// Starts capturing the chosen input at the volume that was set, into
    /// the microphone's track.
    ///
    /// # Errors
    ///
    /// The machine has no input, or it can't be opened.
    pub(in crate::platform::media_engine) fn start(&self) -> Result<(LocalAudioTrack, Captured), MicrophoneError> {
        self.engine.use_chosen(&self.audio, AudioDirection::Input)?;
        self.engine.apply_microphone_volume();
        let track = LocalAudioTrack::create_audio_track(MICROPHONE_TRACK, self.audio.rtc_source());
        Ok((track, Captured))
    }
}

/// A started capture, kept once its track is published.
pub(in crate::platform::media_engine) struct Captured;

impl Captured {
    /// `WebRTC` keeps capturing by itself.
    #[expect(
        clippy::unused_self,
        reason = "called as the PipeWire backend's, which holds its capture"
    )]
    pub(in crate::platform::media_engine) const fn keep(self) {}
}
