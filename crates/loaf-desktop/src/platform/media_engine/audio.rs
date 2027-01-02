//! The audio every connection of a call shares: what was chosen, the one
//! call's audio that is open while a connection is, the microphone's frames
//! handed to each connection, and what to do when the machine's devices
//! change.

use alloc::borrow::Cow;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::super::device_access::GuardedDevice;
use futures_util::FutureExt as _;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use loaf_codecs::audio::{
    self as codecs, AudioError, CallAudio, CallAudioSinks, DeviceWatch, FRAME_SAMPLES, Mix, SAMPLE_RATE, Stopped,
    TrackId,
};
use loaf_core::calls::{
    AudioDevices, AudioDevicesError, AudioDirection, DeviceChoice, DeviceName, PlaybackStopped, Volume,
};
use loaf_core::ports::media_engine::{DeviceNotUsed, MediaError, MediaEvent, MicrophoneError};
use tokio::sync::{broadcast, watch};

use super::devices::{DeviceChange, InUse, Listed};
use super::voices::capture_gain;
use crate::messages;

/// The Linux microphone's cleaning.
#[cfg(target_os = "linux")]
mod cleaner;
pub(super) mod reader;

/// How many reports of the call's audio wait for a connection that is
/// busy; one that falls further behind misses the oldest.
const WAITING_REPORTS: usize = 8;

/// The system's audio as the engine uses it. Tests run the engine's audio
/// on a machine of their own.
pub(super) trait Backend: Send + Sync + 'static {
    /// A call's audio, open.
    type Call: OpenCall;
    /// A watch on the machine's devices, which ends when dropped.
    type Watch: Send;

    /// The machine's audio devices.
    fn list(&self) -> Result<codecs::AudioDevices, AudioError>;

    /// Opens a call's audio that plays on `output` and captures `input`.
    fn open(
        &self,
        input: Option<codecs::DeviceChoice>,
        output: codecs::DeviceChoice,
        sinks: CallAudioSinks,
    ) -> Result<Self::Call, AudioError>;

    /// Has `changed` called each time the machine's devices change.
    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> Result<Self::Watch, AudioError>;

    /// Whether the microphone may be captured now, with nobody asked.
    fn is_microphone_allowed(&self) -> bool;
}

/// A call's audio that is open.
pub(super) trait OpenCall: Send {
    /// What it plays.
    fn mix(&self) -> Mix;
    /// Captures from `input` from now, or from nothing.
    fn move_input(&self, input: Option<codecs::DeviceChoice>) -> Result<(), AudioError>;
    /// Plays on `output` from now.
    fn move_output(&self, output: codecs::DeviceChoice) -> Result<(), AudioError>;
}

/// The machine's own audio, through `loaf-codecs`.
#[derive(Default)]
pub(super) struct SystemAudio;

impl Backend for SystemAudio {
    type Call = CallAudio;
    type Watch = DeviceWatch;

    fn list(&self) -> Result<codecs::AudioDevices, AudioError> {
        codecs::list_devices()
    }

    fn open(
        &self,
        input: Option<codecs::DeviceChoice>,
        output: codecs::DeviceChoice,
        sinks: CallAudioSinks,
    ) -> Result<CallAudio, AudioError> {
        // macOS cleans the microphone in its own voice processing.
        #[cfg(target_os = "macos")]
        let open = CallAudio::open(input, output, sinks);
        #[cfg(target_os = "linux")]
        let open = CallAudio::open(input, output, Box::new(cleaner::WebRtcCleaner::new()), sinks);
        open
    }

    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> Result<DeviceWatch, AudioError> {
        DeviceWatch::start(changed)
    }

    fn is_microphone_allowed(&self) -> bool {
        GuardedDevice::Microphone.is_allowed_already()
    }
}

impl OpenCall for CallAudio {
    fn mix(&self) -> Mix {
        Self::mix(self)
    }

    fn move_input(&self, input: Option<codecs::DeviceChoice>) -> Result<(), AudioError> {
        Self::move_input(self, input)
    }

    fn move_output(&self, output: codecs::DeviceChoice) -> Result<(), AudioError> {
        Self::move_output(self, output)
    }
}

/// The audio every connection shares.
pub(super) struct EngineAudio<B: Backend = SystemAudio> {
    /// The system's audio.
    backend: B,
    /// What was chosen and what is in use.
    state: Mutex<AudioState>,
    /// The call's audio, open while a connection is. Held while it is
    /// opened, moved or closed, which can take a while; `state` is locked
    /// only inside it, and never the other way round.
    call: Mutex<Option<Running<B>>>,
    /// Where the microphone's frames go.
    microphone: Arc<Microphone>,
    /// Marked as changed each time the machine's devices change.
    devices_changed: watch::Sender<()>,
    /// Tells each connection what the call's audio says.
    reports: broadcast::Sender<AudioReport>,
}

/// The call's audio while a connection is open.
struct Running<B: Backend> {
    /// The call's audio.
    call: B::Call,
    /// Marks `devices_changed` until it is dropped.
    _watch: B::Watch,
}

/// What was chosen for a call's audio, and what is in use.
#[derive(Default)]
struct AudioState {
    /// What to capture from.
    input: DeviceChoice,
    /// What to play on.
    output: DeviceChoice,
    /// What is captured from; `None` while nothing is.
    input_in_use: Option<InUse>,
    /// What is played on; `None` while no connection is open.
    output_in_use: Option<InUse>,
    /// How many connections are open.
    open: usize,
    /// How many connections were ever opened.
    opened: u32,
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
    const fn choice(&mut self, direction: AudioDirection) -> &mut DeviceChoice {
        match direction {
            AudioDirection::Input => &mut self.input,
            AudioDirection::Output => &mut self.output,
        }
    }
}

/// What the call's audio says to every connection as it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AudioReport {
    /// The microphone is no longer captured, and wasn't opened again.
    CaptureStopped(DeviceUnusable),
    /// The call's sound stopped playing, and wasn't opened again.
    PlaybackStopped(PlaybackStopped),
    /// The call's sound plays again after it had stopped.
    PlaybackResumed,
}

/// Why a device of the machine can't be captured from or played on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeviceUnusable {
    /// The machine has none for that direction.
    NoDevice,
    /// The system couldn't open it, in its own words.
    NotOpened {
        /// The system's own text.
        message: String,
    },
}

impl DeviceUnusable {
    /// Why, in words, for a device that captures or plays as `direction`
    /// says.
    fn into_message(self, direction: AudioDirection) -> String {
        match self {
            Self::NoDevice => messages::no_device_found(direction).to_owned(),
            Self::NotOpened { message } => message,
        }
    }
}

impl From<AudioError> for DeviceUnusable {
    fn from(error: AudioError) -> Self {
        match error {
            AudioError::NoInput | AudioError::NoOutput => Self::NoDevice,
            AudioError::NoPipeWire { text: _ }
            | AudioError::Refused {
                operation: _,
                code: _,
                text: _,
            } => Self::NotOpened {
                message: error.to_string(),
            },
        }
    }
}

impl From<DeviceUnusable> for MicrophoneError {
    /// Why the microphone isn't published, when its input is what can't be
    /// used.
    fn from(unusable: DeviceUnusable) -> Self {
        match unusable {
            DeviceUnusable::NoDevice => Self::NoInputDevice,
            DeviceUnusable::NotOpened { message } => Self::InputNotOpened { message },
        }
    }
}

/// One connection among those that share the audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ConnectionId(u32);

/// A connection counted as open until this is dropped. With the last one
/// dropped the call's audio closes and nothing is in use.
pub(super) struct OpenConnection<B: Backend = SystemAudio> {
    /// The audio it shares.
    audio: Arc<EngineAudio<B>>,
    /// Which connection it is.
    id: ConnectionId,
}

impl<B: Backend> OpenConnection<B> {
    /// The audio the connection shares.
    pub(super) const fn audio(&self) -> &Arc<EngineAudio<B>> {
        &self.audio
    }

    /// The name in the mix of this connection's track numbered `track`.
    /// Two connections of one call carry tracks of their own.
    pub(super) fn track_id(&self, track: u32) -> TrackId {
        TrackId((u64::from(self.id.0) << 32_u32) | u64::from(track))
    }

    /// Which connection this is.
    pub(super) const fn id(&self) -> ConnectionId {
        self.id
    }

    /// What the call's audio says from now on.
    pub(super) fn reports(&self) -> broadcast::Receiver<AudioReport> {
        self.audio.reports.subscribe()
    }
}

impl<B: Backend> Drop for OpenConnection<B> {
    fn drop(&mut self) {
        self.audio.stop_sending_microphone_to(self.id);
        let mut call = lock(&self.audio.call);
        let mut state = self.audio.state();
        state.open = state.open.saturating_sub(1);
        if state.open == 0 {
            state.input_in_use = None;
            state.output_in_use = None;
            drop(state);
            *call = None;
        }
    }
}

impl<B: Backend + Default> Default for EngineAudio<B> {
    fn default() -> Self {
        Self::on(B::default())
    }
}

impl<B: Backend> EngineAudio<B> {
    /// The engine's audio on `backend`, with nothing open.
    pub(super) fn on(backend: B) -> Self {
        Self {
            backend,
            state: Mutex::default(),
            call: Mutex::new(None),
            microphone: Arc::default(),
            devices_changed: watch::Sender::default(),
            reports: broadcast::Sender::new(WAITING_REPORTS),
        }
    }

    /// What was chosen and what is in use. A poisoned lock only means a
    /// panic elsewhere; each value is assigned whole.
    fn state(&self) -> MutexGuard<'_, AudioState> {
        lock(&self.state)
    }

    /// Whether a connection is open.
    #[cfg(test)]
    fn is_open(&self) -> bool {
        self.state().open > 0
    }

    /// Each change of the machine's devices from now on.
    pub(super) fn devices_changed(&self) -> watch::Receiver<()> {
        self.devices_changed.subscribe()
    }

    /// The machine's devices for `direction`.
    fn listed(&self, direction: AudioDirection) -> Result<Listed, DeviceUnusable> {
        Ok(Listed::of(&self.backend.list()?, direction))
    }

    /// The machine's audio devices.
    ///
    /// # Errors
    ///
    /// The system doesn't give its devices.
    pub(super) fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError> {
        let devices = self.backend.list().map_err(|error| AudioDevicesError {
            text: error.to_string(),
        })?;
        let named = |names: Vec<String>| names.iter().map(|name| DeviceName::from(name.as_str())).collect();
        Ok(AudioDevices {
            default_input: devices.default_input.as_deref().map(DeviceName::from),
            inputs: named(devices.inputs),
            default_output: devices.default_output.as_deref().map(DeviceName::from),
            outputs: named(devices.outputs),
        })
    }

    /// Counts one more connection as open, until what it returns is
    /// dropped, and opens the call's audio on the chosen output when it is
    /// the first.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoAudioOutput`] when the machine has nothing to play
    /// on or the system doesn't open it.
    pub(super) fn open(self: &Arc<Self>) -> Result<OpenConnection<B>, MediaError> {
        // Declared before the call is locked: dropped on an error, it
        // locks the call itself.
        let connection = {
            let mut state = self.state();
            state.open = state.open.saturating_add(1);
            state.opened = state.opened.wrapping_add(1);
            OpenConnection {
                audio: Arc::clone(self),
                id: ConnectionId(state.opened),
            }
        };
        let mut call = lock(&self.call);
        if call.is_none() {
            let (running, output, input) = self.open_call().map_err(|unusable| MediaError::NoAudioOutput {
                message: unusable.into_message(AudioDirection::Output),
            })?;
            *call = Some(running);
            let mut state = self.state();
            state.output_in_use = Some(output);
            state.input_in_use = input;
        }
        drop(call);
        Ok(connection)
    }

    /// Opens the call's audio on the chosen output and starts watching the
    /// machine's devices. It captures the chosen input from the start when
    /// the microphone is allowed already and the machine has one, so the
    /// call's audio isn't opened a second time as the microphone is
    /// published; nothing is captured yet otherwise. Returns the output
    /// and the input in use.
    fn open_call(&self) -> Result<(Running<B>, InUse, Option<InUse>), DeviceUnusable> {
        let (output_choice, input_choice) = {
            let state = self.state();
            (state.output.clone(), state.input.clone())
        };
        let output = self
            .listed(AudioDirection::Output)?
            .select(&output_choice)
            .ok_or(DeviceUnusable::NoDevice)?;
        let input = if self.backend.is_microphone_allowed() {
            // An input list that can't be read is found out at publishing.
            self.listed(AudioDirection::Input)
                .ok()
                .and_then(|listed| listed.select(&input_choice))
        } else {
            None
        };
        let call = self.backend.open(
            input.as_ref().map(|input| codecs_choice(&input.choice)),
            codecs_choice(&output.choice),
            self.sinks(),
        )?;
        let devices_changed = self.devices_changed.clone();
        // Called on a thread of the system's, which is not made to wait.
        let watch = self.backend.watch(Box::new(move || {
            devices_changed.send_replace(());
        }))?;
        Ok((Running { call, _watch: watch }, output, input))
    }

    /// What the call's audio calls as it runs.
    fn sinks(&self) -> CallAudioSinks {
        let microphone = Arc::clone(&self.microphone);
        let reports = self.reports.clone();
        let (opened, stopped) = (reports.clone(), reports.clone());
        // Whether playback stopped and hasn't opened since. A report no
        // connection listens for has nobody left to tell.
        let is_stopped = Arc::new(AtomicBool::new(false));
        let was_stopped = Arc::clone(&is_stopped);
        CallAudioSinks {
            microphone: Box::new(move |frame| microphone.send(frame)),
            playback_opened: Box::new(move |_output| {
                if was_stopped.swap(false, Ordering::Relaxed) {
                    let _told = opened.send(AudioReport::PlaybackResumed);
                }
            }),
            playback_stopped: Box::new(move |playback: Stopped| {
                tracing::error!(output = playback.device, error = %playback.error, "the call's playback stopped");
                is_stopped.store(true, Ordering::Relaxed);
                let _told = stopped.send(AudioReport::PlaybackStopped(PlaybackStopped {
                    output: (!playback.device.is_empty()).then(|| DeviceName::from(playback.device)),
                    reason: playback.error.to_string(),
                }));
            }),
            capture_stopped: Box::new(move |capture: Stopped| {
                tracing::warn!(input = capture.device, error = %capture.error, "the microphone's capture stopped");
                let _told = reports.send(AudioReport::CaptureStopped(capture.error.into()));
            }),
        }
    }

    /// What the call's audio plays; `None` while no connection is open.
    pub(super) fn mix(&self) -> Option<Mix> {
        lock(&self.call).as_ref().map(|running| running.call.mix())
    }

    /// Captures from the chosen input, or the system's default when the
    /// machine doesn't have it.
    ///
    /// # Errors
    ///
    /// The machine has no input, or the system couldn't open it.
    pub(super) fn capture(&self) -> Result<(), DeviceUnusable> {
        // The call's audio keeps playing when its input doesn't open, and
        // says so before the move is answered.
        let mut stopped = self.reports.subscribe();
        self.use_chosen(AudioDirection::Input)?;
        match stopped.try_recv() {
            Ok(AudioReport::CaptureStopped(unusable)) => {
                self.state().input_in_use = None;
                Err(unusable)
            }
            Ok(AudioReport::PlaybackStopped(_) | AudioReport::PlaybackResumed) | Err(_) => Ok(()),
        }
    }

    /// Chooses `choice` for `direction`, and moves the call's audio to it
    /// when that direction is in use.
    ///
    /// # Errors
    ///
    /// The machine has no such device, or the system couldn't open it.
    pub(super) fn choose(&self, direction: AudioDirection, choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        let in_use = {
            let mut state = self.state();
            *state.choice(direction) = choice.clone();
            state.in_use(direction).is_some()
        };
        if !in_use {
            return Ok(());
        }
        self.use_chosen(direction).map_err(|unusable| DeviceNotUsed {
            message: unusable.into_message(direction),
        })
    }

    /// Moves the call's audio to what was chosen for `direction`, or the
    /// system's default when the machine doesn't have it. Nothing is moved
    /// with no connection open.
    fn use_chosen(&self, direction: AudioDirection) -> Result<(), DeviceUnusable> {
        let call = lock(&self.call);
        let Some(running) = call.as_ref() else {
            return Ok(());
        };
        let choice = self.state().choice(direction).clone();
        let device = self
            .listed(direction)?
            .select(&choice)
            .ok_or(DeviceUnusable::NoDevice)?;
        move_to(&running.call, direction, &device.choice)?;
        *self.state().in_use(direction) = Some(device);
        Ok(())
    }

    /// Hands the microphone's frames to `source`, which `connection`
    /// publishes, from now until that connection closes.
    pub(super) fn send_microphone_to(&self, connection: ConnectionId, source: NativeAudioSource) {
        let mut takers = lock(&self.microphone.takers);
        takers.sources.retain(|(taker, _)| *taker != connection);
        takers.sources.push((connection, source));
    }

    /// Stops handing the microphone's frames to `connection`, whose track
    /// the backend didn't take.
    pub(super) fn stop_sending_microphone_to(&self, connection: ConnectionId) {
        lock(&self.microphone.takers)
            .sources
            .retain(|(taker, _)| *taker != connection);
    }

    /// Sends the microphone at `volume` from now.
    pub(super) fn set_microphone_volume(&self, volume: Volume) {
        lock(&self.microphone.takers).gain = capture_gain(volume);
    }

    /// Takes in a change of the machine's devices. A device in use that
    /// went away is reported and the call's audio is moved to the system's
    /// default; a new default is followed by the call's audio itself, and
    /// only what is in use is noted here.
    pub(super) fn follow_devices(&self) -> Vec<MediaEvent> {
        let call = lock(&self.call);
        let Some(running) = call.as_ref() else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for direction in [AudioDirection::Input, AudioDirection::Output] {
            let Some(in_use) = self.state().in_use(direction).clone() else {
                continue;
            };
            let Ok(list) = self.listed(direction) else {
                continue;
            };
            let change = in_use.after(&list);
            let Some(default) = list.select(&DeviceChoice::SystemDefault) else {
                continue;
            };
            match change {
                DeviceChange::None => continue,
                DeviceChange::Followed => {}
                DeviceChange::FellBack { gone, now } => {
                    if let Err(error) = move_to(&running.call, direction, &default.choice) {
                        tracing::warn!(%error, ?direction, "couldn't move to the system's default device");
                        continue;
                    }
                    events.push(MediaEvent::DeviceFellBack { direction, gone, now });
                }
            }
            *self.state().in_use(direction) = Some(default);
        }
        events
    }
}

/// Moves `call` to `choice` in `direction`.
fn move_to(call: &impl OpenCall, direction: AudioDirection, choice: &DeviceChoice) -> Result<(), AudioError> {
    match direction {
        AudioDirection::Input => call.move_input(Some(codecs_choice(choice))),
        AudioDirection::Output => call.move_output(codecs_choice(choice)),
    }
}

/// `choice` as the call's audio takes it.
fn codecs_choice(choice: &DeviceChoice) -> codecs::DeviceChoice {
    match choice {
        DeviceChoice::SystemDefault => codecs::DeviceChoice::SystemDefault,
        DeviceChoice::Device(name) => codecs::DeviceChoice::Named(name.as_str().to_owned()),
    }
}

/// Where the microphone's frames go: to each connection that publishes
/// it.
#[derive(Default)]
struct Microphone {
    /// Who takes the frames, and how loud.
    takers: Mutex<MicrophoneTakers>,
}

/// The connections' sources for the microphone, and its volume.
struct MicrophoneTakers {
    /// What each sample is multiplied by; 1 sends it as captured.
    gain: f32,
    /// Each publishing connection's source.
    sources: Vec<(ConnectionId, NativeAudioSource)>,
}

impl Default for MicrophoneTakers {
    fn default() -> Self {
        Self {
            gain: 1.0,
            sources: Vec::new(),
        }
    }
}

impl Microphone {
    /// Gives `frame`, at the volume that was set, to each connection. The
    /// sources queue nothing, so a frame is taken or lost at once.
    fn send(&self, frame: &[i16; FRAME_SAMPLES]) {
        let takers = lock(&self.takers);
        if takers.sources.is_empty() {
            return;
        }
        let samples = scaled(frame, takers.gain);
        let frame = AudioFrame {
            data: Cow::Borrowed(&samples[..]),
            sample_rate: SAMPLE_RATE,
            num_channels: 1,
            samples_per_channel: u32::try_from(FRAME_SAMPLES).unwrap_or(u32::MAX),
        };
        for (_, source) in &takers.sources {
            if let Some(Err(error)) = source.capture_frame(&frame).now_or_never() {
                tracing::warn!(error = %error.message, "a frame of the microphone wasn't taken");
            }
        }
    }
}

/// `frame` with each sample multiplied by `gain` and held within 16 bits.
#[expect(
    clippy::float_arithmetic,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a sample times a gain, held within an i16 before it is made one"
)]
fn scaled(frame: &[i16; FRAME_SAMPLES], gain: f32) -> [i16; FRAME_SAMPLES] {
    frame.map(|sample| (f32::from(sample) * gain).clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16)
}

/// What `value` holds. A poisoned lock only means a panic elsewhere; each
/// value is assigned whole.
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod unit_tests {
    use loaf_codecs::audio::{
        self as codecs, AudioError, AudioOperation, CallAudioSinks, Mix, OpenedSink, Stopped, StoppedSink,
    };
    use loaf_core::calls::PlaybackStopped;
    use loaf_core::calls::{AudioDirection, DeviceChoice, DeviceName, Volume};
    use loaf_core::ports::media_engine::{MediaError, MediaEvent, MicrophoneError};

    use super::*;

    /// What the fake machine was asked to move.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Move {
        /// Its capture.
        Input(Option<codecs::DeviceChoice>),
        /// Its playback.
        Output(codecs::DeviceChoice),
    }

    /// A machine whose devices and calls a test sets and reads.
    #[derive(Default)]
    struct Machine {
        /// The devices it has.
        devices: codecs::AudioDevices,
        /// How many calls' audio are open on it.
        open: usize,
        /// What each was opened on: its input and its output.
        opened: Vec<(Option<codecs::DeviceChoice>, codecs::DeviceChoice)>,
        /// Each move asked of an open one.
        moves: Vec<Move>,
        /// What the open one says a stopped capture to.
        capture_stopped: Option<StoppedSink>,
        /// What the open one says a stopped playback to.
        playback_stopped: Option<StoppedSink>,
        /// What the open one says each opened playback to.
        playback_opened: Option<OpenedSink>,
        /// Whether its input can't be opened.
        refuses_input: bool,
        /// Whether the microphone may be captured without asking anyone.
        is_microphone_allowed: bool,
    }

    /// The backend a test's engine audio runs on.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Machine>>);

    impl Fake {
        /// A machine with one output and one input, both its defaults.
        fn with_speakers_and_microphone() -> Self {
            let fake = Self::default();
            lock(&fake.0).devices = codecs::AudioDevices {
                inputs: vec!["Microphone".to_owned()],
                default_input: Some("Microphone".to_owned()),
                outputs: vec!["Speakers".to_owned()],
                default_output: Some("Speakers".to_owned()),
            };
            fake
        }

        /// Adds the output `name` to the machine.
        fn plug_in_output(&self, name: &str) {
            lock(&self.0).devices.outputs.push(name.to_owned());
        }
    }

    /// A call's audio open on a fake machine.
    struct FakeCall {
        /// The machine it is open on.
        machine: Arc<Mutex<Machine>>,
        /// What it plays.
        mix: Mix,
    }

    impl Drop for FakeCall {
        fn drop(&mut self) {
            let mut machine = lock(&self.machine);
            machine.open = machine.open.saturating_sub(1);
        }
    }

    impl Backend for Fake {
        type Call = FakeCall;
        type Watch = ();

        fn list(&self) -> Result<codecs::AudioDevices, AudioError> {
            Ok(lock(&self.0).devices.clone())
        }

        fn open(
            &self,
            input: Option<codecs::DeviceChoice>,
            output: codecs::DeviceChoice,
            sinks: CallAudioSinks,
        ) -> Result<FakeCall, AudioError> {
            let mut machine = lock(&self.0);
            machine.open = machine.open.saturating_add(1);
            machine.opened.push((input, output));
            machine.capture_stopped = Some(sinks.capture_stopped);
            machine.playback_stopped = Some(sinks.playback_stopped);
            (sinks.playback_opened)("Speakers");
            machine.playback_opened = Some(sinks.playback_opened);
            Ok(FakeCall {
                machine: Arc::clone(&self.0),
                mix: Mix::default(),
            })
        }

        fn watch(&self, _changed: Box<dyn Fn() + Send + Sync>) -> Result<(), AudioError> {
            Ok(())
        }

        fn is_microphone_allowed(&self) -> bool {
            lock(&self.0).is_microphone_allowed
        }
    }

    impl OpenCall for FakeCall {
        fn mix(&self) -> Mix {
            self.mix.clone()
        }

        fn move_input(&self, input: Option<codecs::DeviceChoice>) -> Result<(), AudioError> {
            let mut machine = lock(&self.machine);
            machine.moves.push(Move::Input(input));
            // As the call's audio does: it keeps playing and says so.
            if machine.refuses_input
                && let Some(say) = &machine.capture_stopped
            {
                say(Stopped {
                    device: "Microphone".to_owned(),
                    error: AudioError::NoInput,
                });
            }
            Ok(())
        }

        fn move_output(&self, output: codecs::DeviceChoice) -> Result<(), AudioError> {
            lock(&self.machine).moves.push(Move::Output(output));
            Ok(())
        }
    }

    /// The engine's audio on `fake`.
    fn audio_on(fake: &Fake) -> Arc<EngineAudio<Fake>> {
        Arc::new(EngineAudio::on(fake.clone()))
    }

    /// The device named `name`, chosen.
    fn device(name: &str) -> DeviceChoice {
        DeviceChoice::Device(DeviceName::from(name))
    }

    /// `name` in use as the system's default.
    fn default_in_use(name: &str) -> InUse {
        InUse {
            choice: DeviceChoice::SystemDefault,
            name: name.to_owned(),
        }
    }

    #[test]
    fn the_first_connection_opens_the_calls_audio_on_the_chosen_output() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);

        let _connection = audio.open().unwrap();

        assert_eq!(lock(&fake.0).opened, [(None, codecs::DeviceChoice::SystemDefault)]);
        assert_eq!(audio.state().output_in_use, Some(default_in_use("Speakers")));
    }

    #[test]
    fn a_join_with_the_microphone_allowed_already_captures_from_the_start() {
        let fake = Fake::with_speakers_and_microphone();
        lock(&fake.0).is_microphone_allowed = true;
        let audio = audio_on(&fake);

        let _connection = audio.open().unwrap();

        assert_eq!(
            lock(&fake.0).opened,
            [(
                Some(codecs::DeviceChoice::SystemDefault),
                codecs::DeviceChoice::SystemDefault
            )]
        );
        assert_eq!(audio.state().input_in_use, Some(default_in_use("Microphone")));
    }

    #[test]
    fn a_join_on_a_machine_with_no_input_plays_all_the_same() {
        let fake = Fake::with_speakers_and_microphone();
        {
            let mut machine = lock(&fake.0);
            machine.is_microphone_allowed = true;
            machine.devices.inputs.clear();
            machine.devices.default_input = None;
        }
        let audio = audio_on(&fake);

        let _connection = audio.open().unwrap();

        assert_eq!(lock(&fake.0).opened, [(None, codecs::DeviceChoice::SystemDefault)]);
        assert_eq!(audio.state().input_in_use, None);
    }

    #[test]
    fn one_connection_closing_keeps_the_sound() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);
        let first = audio.open().unwrap();
        let second = audio.open().unwrap();

        drop(first);
        assert_eq!(lock(&fake.0).open, 1);
        assert_eq!(lock(&fake.0).opened.len(), 1);

        drop(second);
        assert_eq!(lock(&fake.0).open, 0);
        assert_eq!(audio.state().output_in_use, None);
    }

    #[test]
    fn a_connection_opened_as_the_last_closes_keeps_its_output_in_use() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);
        let leaving = audio.open().unwrap();
        // The next call's connection opens while the last of this one's
        // closes.
        let joining = audio.open().unwrap();
        drop(leaving);

        assert_eq!(audio.state().output_in_use, Some(default_in_use("Speakers")));
        drop(joining);
        assert_eq!(audio.state().output_in_use, None);
    }

    #[test]
    fn tracks_of_two_connections_play_apart() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);
        let first = audio.open().unwrap();
        let second = audio.open().unwrap();
        let mix = audio.mix().unwrap();

        // Each connection's first track.
        mix.push(first.track_id(0), &[0.25; 2]);
        mix.push(second.track_id(0), &[0.5; 2]);

        assert_ne!(first.track_id(0), second.track_id(0));
        let mut out = [0.0; 2];
        mix.fill(&mut out);
        assert_eq!(out, [0.75; 2]);
    }

    #[test]
    fn a_machine_with_no_output_connects_to_nothing() {
        let fake = Fake::default();
        let audio = audio_on(&fake);

        let refused = audio.open().err();

        assert_eq!(
            refused,
            Some(MediaError::NoAudioOutput {
                message: "no output device was found".to_owned()
            })
        );
        assert_eq!(lock(&fake.0).open, 0);
        assert!(!audio.is_open());
    }

    #[test]
    fn a_device_chosen_with_no_connection_open_is_not_in_use() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);

        audio.choose(AudioDirection::Output, &device("Speakers")).unwrap();

        assert_eq!(audio.state().output_in_use, None);
        assert_eq!(lock(&fake.0).moves, []);
    }

    #[test]
    fn an_output_chosen_during_a_call_is_moved_to() {
        let fake = Fake::with_speakers_and_microphone();
        fake.plug_in_output("AirPods");
        let audio = audio_on(&fake);
        let _connection = audio.open().unwrap();

        audio.choose(AudioDirection::Output, &device("AirPods")).unwrap();

        let airpods = codecs::DeviceChoice::Named("AirPods".to_owned());
        assert_eq!(lock(&fake.0).moves, [Move::Output(airpods)]);
        let in_use = InUse {
            choice: device("AirPods"),
            name: "AirPods".to_owned(),
        };
        assert_eq!(audio.state().output_in_use, Some(in_use));
    }

    #[test]
    fn capturing_moves_the_call_to_the_chosen_input() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);
        let _connection = audio.open().unwrap();

        audio.capture().unwrap();

        let default = codecs::DeviceChoice::SystemDefault;
        assert_eq!(lock(&fake.0).moves, [Move::Input(Some(default))]);
        assert_eq!(audio.state().input_in_use, Some(default_in_use("Microphone")));
    }

    #[test]
    fn a_machine_with_no_input_captures_nothing() {
        let fake = Fake::with_speakers_and_microphone();
        {
            let mut machine = lock(&fake.0);
            machine.devices.inputs.clear();
            machine.devices.default_input = None;
        }
        let audio = audio_on(&fake);
        let _connection = audio.open().unwrap();

        let refused = audio.capture().map_err(MicrophoneError::from);

        assert_eq!(refused, Err(MicrophoneError::NoInputDevice));
        assert_eq!(lock(&fake.0).moves, []);
    }

    #[test]
    fn an_input_the_system_doesnt_open_is_not_captured() {
        let fake = Fake::with_speakers_and_microphone();
        lock(&fake.0).refuses_input = true;
        let audio = audio_on(&fake);
        let _connection = audio.open().unwrap();

        let refused = audio.capture();

        assert_eq!(refused, Err(DeviceUnusable::NoDevice));
        assert_eq!(audio.state().input_in_use, None);
    }

    #[test]
    fn a_chosen_device_that_went_away_moves_to_the_default_and_says_so() {
        let fake = Fake::with_speakers_and_microphone();
        fake.plug_in_output("AirPods");
        let audio = audio_on(&fake);
        audio.choose(AudioDirection::Output, &device("AirPods")).unwrap();
        let _connection = audio.open().unwrap();

        lock(&fake.0).devices.outputs.retain(|name| name != "AirPods");
        let events = audio.follow_devices();

        assert_eq!(
            events,
            [MediaEvent::DeviceFellBack {
                direction: AudioDirection::Output,
                gone: "AirPods".to_owned(),
                now: "Speakers".to_owned(),
            }]
        );
        assert_eq!(lock(&fake.0).moves, [Move::Output(codecs::DeviceChoice::SystemDefault)]);
        assert_eq!(audio.state().output_in_use, Some(default_in_use("Speakers")));
    }

    #[test]
    fn a_new_default_moves_nothing_here() {
        let fake = Fake::with_speakers_and_microphone();
        fake.plug_in_output("AirPods");
        let audio = audio_on(&fake);
        let _connection = audio.open().unwrap();

        lock(&fake.0).devices.default_output = Some("AirPods".to_owned());
        let events = audio.follow_devices();

        // The call's audio follows the system's default by itself.
        assert_eq!(events, []);
        assert_eq!(lock(&fake.0).moves, []);
        assert_eq!(audio.state().output_in_use, Some(default_in_use("AirPods")));
    }

    #[test]
    fn capture_that_stopped_reaches_each_connection() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);
        let connection = audio.open().unwrap();
        let mut stopped = connection.reports();

        let say = lock(&fake.0).capture_stopped.take().unwrap();
        say(Stopped {
            device: "Microphone".to_owned(),
            error: AudioError::NoInput,
        });

        assert_eq!(
            stopped.try_recv().ok(),
            Some(AudioReport::CaptureStopped(DeviceUnusable::NoDevice))
        );
    }

    #[test]
    fn playback_that_stopped_reaches_each_connection_with_its_device_and_reason() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);
        let connection = audio.open().unwrap();
        let mut reports = connection.reports();

        let say = lock(&fake.0).playback_stopped.take().unwrap();
        say(Stopped {
            device: "Speakers".to_owned(),
            error: AudioError::NoOutput,
        });

        let stopped = PlaybackStopped {
            output: Some(DeviceName::from("Speakers")),
            reason: AudioError::NoOutput.to_string(),
        };
        assert_eq!(reports.try_recv().ok(), Some(AudioReport::PlaybackStopped(stopped)));
    }

    #[test]
    fn playback_that_opens_after_it_stopped_has_resumed() {
        let fake = Fake::with_speakers_and_microphone();
        let audio = audio_on(&fake);
        let connection = audio.open().unwrap();
        let mut reports = connection.reports();
        let (stopped, opened) = {
            let mut machine = lock(&fake.0);
            (
                machine.playback_stopped.take().unwrap(),
                machine.playback_opened.take().unwrap(),
            )
        };

        // Opening at first, or again while it plays, is nothing to say.
        opened("Speakers");
        assert_eq!(reports.try_recv().ok(), None);

        stopped(Stopped {
            device: String::new(),
            error: AudioError::NoOutput,
        });
        opened("Speakers");

        let gone = PlaybackStopped {
            output: None,
            reason: AudioError::NoOutput.to_string(),
        };
        assert_eq!(reports.try_recv().ok(), Some(AudioReport::PlaybackStopped(gone)));
        assert_eq!(reports.try_recv().ok(), Some(AudioReport::PlaybackResumed));
    }

    #[test]
    fn a_refusal_of_the_system_keeps_its_words() {
        let refused = AudioError::Refused {
            operation: AudioOperation::OpenInput,
            code: Some(-10_875_i32),
            text: "the unit failed to initialise".to_owned(),
        };
        let words = refused.to_string();

        assert_eq!(
            MicrophoneError::from(DeviceUnusable::from(refused)),
            MicrophoneError::InputNotOpened { message: words }
        );
    }

    #[test]
    fn the_microphones_volume_scales_its_frames() {
        let frame = [1_000_i16; 480];

        assert_eq!(scaled(&frame, capture_gain(Volume::try_from(50).unwrap()))[0], 500);
        assert_eq!(scaled(&[i16::MAX; 480], 2.0)[0], i16::MAX);
    }
}
