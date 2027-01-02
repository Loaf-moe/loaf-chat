//! A call's audio on macOS, through Core Audio: Apple's voice-processing
//! unit while the microphone is captured, the plain output unit while the
//! call is only played.

use alloc::borrow::ToOwned as _;
use alloc::string::{String, ToString as _};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use core::{iter, mem};
use std::io;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};

use self::capture::{Captured, FrameThread};
use self::devices::{FormatWatch, PlayOnly, RestartWatch, device_id, nominal_rate};
use self::unit::{Unit, UnitKind};
use super::devices::{Direction, resolve};
use super::following::{Following, Step, Told};
use super::sinks::{CallAudioSinks, OpenedSink, Stopped, StoppedSink};
use super::{AudioDevices, AudioError, AudioOperation, DeviceChoice, Mix};

mod capture;
mod devices;
mod unit;

pub use devices::{DeviceWatch, list_devices};

/// Core Audio's refusal of `operation`, with its code and text.
fn refused(operation: AudioOperation) -> impl FnOnce(coreaudio::Error) -> AudioError {
    move |error| AudioError::Refused {
        operation,
        code: Some(error.as_os_status()),
        text: error.to_string(),
    }
}

/// The system's refusal to start a thread, with its code and text.
fn thread_refused(error: &io::Error) -> AudioError {
    AudioError::Refused {
        operation: AudioOperation::StartStream,
        code: error.raw_os_error(),
        text: error.to_string(),
    }
}

/// A call's audio: the chosen output plays the mix, and the chosen input,
/// when there is one, is captured and cleaned. It follows its devices as
/// they change. Dropped, both directions close.
pub struct CallAudio {
    /// What is played.
    mix: Mix,
    /// What the worker is told.
    messages: Sender<Message>,
    /// The thread that owns the unit, until it is joined.
    worker: Option<JoinHandle<()>>,
    /// The thread that makes the microphone's frames.
    _frames: FrameThread,
}

impl CallAudio {
    /// Opens the call's audio: `output` plays, and `input`, when given and
    /// the Mac has it, is captured. A microphone that can't be opened is
    /// said through `sinks` and the call still plays.
    ///
    /// # Errors
    ///
    /// When the Mac has no output, or Core Audio refuses to play on it.
    pub fn open(input: Option<DeviceChoice>, output: DeviceChoice, sinks: CallAudioSinks) -> Result<Self, AudioError> {
        let CallAudioSinks {
            microphone,
            playback_opened,
            playback_stopped,
            capture_stopped,
        } = sinks;
        let (frames, captured) = FrameThread::start(microphone).map_err(|error| thread_refused(&error))?;
        let (messages, told) = mpsc::channel();
        let mix = Mix::default();
        let mut worker = Worker {
            input,
            output,
            capturing: Following::default(),
            playing: Following::default(),
            open: None,
            mix: mix.clone(),
            captured,
            flowed: Arc::new(AtomicBool::new(false)),
            playback_opened,
            playback_stopped,
            capture_stopped,
            messages: messages.clone(),
            watches: None,
        };
        worker.watch()?;
        worker.open(&list_devices()?).map_err(|stopped| stopped.error)?;
        let worker = thread::Builder::new()
            .name("loaf-call-audio".into())
            .spawn(move || worker.run(&told))
            .map_err(|error| thread_refused(&error))?;
        Ok(Self {
            mix,
            messages,
            worker: Some(worker),
            _frames: frames,
        })
    }

    /// The mix the output plays: push each remote track into it.
    #[must_use]
    pub fn mix(&self) -> Mix {
        self.mix.clone()
    }

    /// Captures from `input` from now, or from nothing.
    ///
    /// # Errors
    ///
    /// When the call's audio could not be opened again to play.
    pub fn move_input(&self, input: Option<DeviceChoice>) -> Result<(), AudioError> {
        self.ask(|answer| Message::MoveInput(input, answer))
    }

    /// Plays on `output` from now.
    ///
    /// # Errors
    ///
    /// When the Mac has no output, or Core Audio refuses to play on it.
    pub fn move_output(&self, output: DeviceChoice) -> Result<(), AudioError> {
        self.ask(|answer| Message::MoveOutput(output, answer))
    }

    /// Sends the worker what `message` makes and waits for its answer.
    fn ask(&self, message: impl FnOnce(SyncSender<Moved>) -> Message) -> Moved {
        let (answer, answered) = mpsc::sync_channel(1);
        // A worker that is gone drops the answer's sender, which is read
        // below as the stream having stopped.
        let _sent = self.messages.send(message(answer));
        answered.recv().unwrap_or_else(|_| {
            Err(AudioError::Refused {
                operation: AudioOperation::StartStream,
                code: None,
                text: "the call's audio thread stopped".to_owned(),
            })
        })
    }
}

impl Drop for CallAudio {
    fn drop(&mut self) {
        let _sent = self.messages.send(Message::Close);
        if let Some(worker) = self.worker.take() {
            // A panic in a sink ended the thread already.
            let _joined = worker.join();
        }
    }
}

/// How a move ended.
type Moved = Result<(), AudioError>;

/// What the worker is sent.
enum Message {
    /// The system told of a change.
    Told(Told),
    /// Capture from this input, or from nothing.
    MoveInput(Option<DeviceChoice>, SyncSender<Moved>),
    /// Play on this output.
    MoveOutput(DeviceChoice, SyncSender<Moved>),
    /// Close both directions and end.
    Close,
}

/// The unit that is open, and what it was opened on.
struct Open {
    /// The unit. Dropped, it stops.
    _unit: Unit,
    /// Marks the devices that only play while voice processing is open.
    /// Declared after the unit, so it outlasts it.
    _play_only: Option<PlayOnly>,
    /// The Core Audio id of the input it captures, when it captures.
    input: Option<u32>,
    /// The Core Audio id of the output it plays on.
    output: u32,
    /// The rates the two devices ran at once it was open.
    rates: Rates,
    /// Tells the worker when either device's rate changes.
    _formats: Vec<FormatWatch>,
}

/// The rates an input and an output run at, in hertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rates {
    /// The input's, when there is one.
    input: Option<u32>,
    /// The output's.
    output: Option<u32>,
}

impl Rates {
    /// The rates the devices with these Core Audio ids run at now.
    fn read(input: Option<u32>, output: u32) -> Self {
        Self {
            input: input.and_then(nominal_rate),
            output: nominal_rate(output),
        }
    }
}

/// The watches that last as long as the call's audio.
struct Watches {
    /// The Mac's devices and defaults.
    _devices: DeviceWatch,
    /// Core Audio's restarts.
    _restarts: RestartWatch,
}

/// Owns the unit and opens it again as the Mac's devices change.
struct Worker {
    /// The input to capture; `None` while nothing is captured.
    input: Option<DeviceChoice>,
    /// The output to play on.
    output: DeviceChoice,
    /// The capture, followed.
    capturing: Following,
    /// The playback, followed.
    playing: Following,
    /// The unit, while one is open.
    open: Option<Open>,
    /// What the unit plays.
    mix: Mix,
    /// Where the unit leaves the microphone.
    captured: Arc<Captured>,
    /// Whether the open unit was asked for sound yet.
    flowed: Arc<AtomicBool>,
    /// Told each device playback opens on.
    playback_opened: OpenedSink,
    /// Told when playback stopped for good.
    playback_stopped: StoppedSink,
    /// Told when capture stopped for good.
    capture_stopped: StoppedSink,
    /// The worker's own messages, for the watches it starts.
    messages: Sender<Message>,
    /// The watches on the system.
    watches: Option<Watches>,
}

impl Worker {
    /// Takes messages until it is told to close.
    fn run(mut self, messages: &Receiver<Message>) {
        while let Ok(first) = messages.recv() {
            let mut told = Vec::new();
            let mut answers = Vec::new();
            let mut playing_before = None;
            // Everything that arrived while the last step ran is one step.
            for message in iter::once(first).chain(messages.try_iter()) {
                match message {
                    Message::Close => return,
                    Message::Told(one) => told.push(one),
                    Message::MoveInput(input, answer) => {
                        self.input = input;
                        told.push(Told::Chosen);
                        answers.push(answer);
                    }
                    Message::MoveOutput(output, answer) => {
                        let was = mem::replace(&mut self.output, output);
                        // The first of several moves taken at once holds
                        // the output that was playing.
                        playing_before.get_or_insert(was);
                        told.push(Told::Chosen);
                        answers.push(answer);
                    }
                }
            }
            let followed = self.follow(&told);
            if followed.is_err()
                && let Some(was) = playing_before
            {
                // The output moved to doesn't play: the call goes back to
                // the one that did. Whoever asked hears of the failure.
                self.output = was;
                if let Err(error) = self.follow(&[Told::Chosen]) {
                    tracing::error!(%error, "the call's sound didn't go back to the output it was on");
                }
            }
            for answer in answers {
                // Whoever asked may have stopped waiting.
                let _answered = answer.send(followed.clone());
            }
        }
    }

    /// Starts the watches on the Mac's devices and on Core Audio itself.
    fn watch(&mut self) -> Result<(), AudioError> {
        // The old ones go first: after a restart Core Audio knows none.
        self.watches = None;
        let changed = self.messages.clone();
        let restarted = self.messages.clone();
        let flowed = Arc::clone(&self.flowed);
        self.watches = Some(Watches {
            _devices: DeviceWatch::start(move || {
                // The worker being gone means the call's audio closed.
                let _sent = changed.send(Message::Told(Told::DevicesChanged));
            })?,
            _restarts: RestartWatch::start(move || {
                let stopped = Told::StreamStopped {
                    flowed: flowed.load(Ordering::Acquire),
                };
                let _sent = restarted.send(Message::Told(stopped));
            })?,
        });
        Ok(())
    }

    /// Does what `told` asks for: nothing, the unit opened again, or a
    /// direction said to have stopped.
    fn follow(&mut self, told: &[Told]) -> Result<(), AudioError> {
        if told.iter().any(|one| matches!(one, Told::StreamStopped { flowed: _ })) {
            self.watch()?;
        }
        let devices = list_devices()?;
        // A rate that is what it was when the unit opened is the headset
        // settling as it was opened, not a change to follow.
        let rates_changed = self
            .open
            .as_ref()
            .is_some_and(|open| open.rates != Rates::read(open.input, open.output));
        let told = told
            .iter()
            .copied()
            .filter(|one| *one != Told::FormatChanged || rates_changed)
            .collect::<Vec<_>>();

        let was_playing = self.playing.open_on().unwrap_or_default().to_owned();
        let was_capturing = self.capturing.open_on().map(ToOwned::to_owned);
        let play = self.playing.take_in(
            told.iter().copied(),
            &self.output,
            &devices.outputs,
            devices.default_output.as_deref(),
        );
        let capture = match &self.input {
            Some(input) => self.capturing.take_in(
                told.iter().copied(),
                input,
                &devices.inputs,
                devices.default_input.as_deref(),
            ),
            // Nothing is to be captured: a unit that captures is opened
            // again without its microphone.
            None if was_capturing.is_some() => Step::Open,
            None => Step::Nothing,
        };

        if capture == Step::Report
            && let Some(device) = was_capturing
        {
            let error = stopped_for(resolve_input(self.input.as_ref(), &devices), AudioError::NoInput);
            (self.capture_stopped)(Stopped { device, error });
        }
        if play == Step::Report {
            self.open = None;
            let resolved = resolve(&self.output, &devices.outputs, devices.default_output.as_deref());
            let error = stopped_for(resolved, AudioError::NoOutput);
            (self.playback_stopped)(Stopped {
                device: was_playing,
                error: error.clone(),
            });
            return Err(error);
        }
        if play == Step::Open || capture != Step::Nothing {
            return self.open(&devices).map_err(|stopped| {
                (self.playback_stopped)(stopped.clone());
                stopped.error
            });
        }
        Ok(())
    }

    /// Opens the unit on what the choices resolve to among `devices`,
    /// closing the one that was open. A microphone that can't be opened
    /// is said and the call plays without it; what is returned as an error
    /// is playback that could not be opened.
    fn open(&mut self, devices: &AudioDevices) -> Result<(), Stopped> {
        self.open = None;
        let default_output = devices.default_output.as_deref();
        let output = resolve(&self.output, &devices.outputs, default_output)
            .and_then(|name| Some((name, device_id(name, Direction::Output)?)));
        let Some((output_name, output)) = output else {
            self.playing.open_failed();
            self.capturing = Following::default();
            return Err(Stopped {
                device: String::new(),
                error: AudioError::NoOutput,
            });
        };

        let input = resolve_input(self.input.as_ref(), devices)
            .and_then(|name| Some((name, device_id(name, Direction::Input)?)));
        if let Some((input_name, input)) = input {
            match self.open_unit(UnitKind::VoiceProcessing { input }, output) {
                Ok(open) => {
                    self.open = Some(open);
                    self.capturing.opened(input_name);
                    (self.playback_opened)(output_name);
                    self.playing.opened(output_name);
                    return Ok(());
                }
                Err(error) => {
                    self.capturing.open_failed();
                    (self.capture_stopped)(Stopped {
                        device: input_name.to_owned(),
                        error,
                    });
                }
            }
        } else {
            self.capturing = Following::default();
        }

        match self.open_unit(UnitKind::Output, output) {
            Ok(open) => {
                self.open = Some(open);
                (self.playback_opened)(output_name);
                self.playing.opened(output_name);
                Ok(())
            }
            Err(error) => {
                self.playing.open_failed();
                Err(Stopped {
                    device: output_name.to_owned(),
                    error,
                })
            }
        }
    }

    /// Opens a unit of `kind` that plays the mix on the output with the
    /// Core Audio id `output`, and watches the rates of its devices.
    fn open_unit(&self, kind: UnitKind, output: u32) -> Result<Open, AudioError> {
        self.flowed.store(false, Ordering::Release);
        let captured = Arc::clone(&self.captured);
        let mix = self.mix.clone();
        let flowed = Arc::clone(&self.flowed);
        let play_only = matches!(kind, UnitKind::VoiceProcessing { input: _ }).then(PlayOnly::mark);
        let unit = Unit::open(
            kind,
            output,
            move |samples, channels| captured.leave(samples, channels),
            move |out| {
                mix.fill(out);
                flowed.store(true, Ordering::Release);
            },
        )?;
        let input = match kind {
            UnitKind::VoiceProcessing { input } => Some(input),
            UnitKind::Output => None,
        };
        let formats = input
            .into_iter()
            .chain(iter::once(output))
            .map(|device| {
                let changed = self.messages.clone();
                FormatWatch::start(device, move || {
                    // The worker being gone means the call's audio closed.
                    let _sent = changed.send(Message::Told(Told::FormatChanged));
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Open {
            _unit: unit,
            _play_only: play_only,
            input,
            output,
            rates: Rates::read(input, output),
            _formats: formats,
        })
    }
}

/// The name of the input to capture among `devices` for the choice
/// `input`; `None` when nothing is to be captured or the Mac has no input.
fn resolve_input<'devices>(input: Option<&DeviceChoice>, devices: &'devices AudioDevices) -> Option<&'devices str> {
    resolve(input?, &devices.inputs, devices.default_input.as_deref())
}

/// Why a direction stopped: `missing` when its choice resolves to no
/// device, else a stream that stopped before it carried any sound.
fn stopped_for(resolved: Option<&str>, missing: AudioError) -> AudioError {
    match resolved {
        None => missing,
        Some(_) => AudioError::Refused {
            operation: AudioOperation::StartStream,
            code: None,
            text: "Core Audio restarted and the stream carried no sound again".to_owned(),
        },
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::boxed::Box;
    use core::time::Duration;
    use std::sync::mpsc;

    use super::*;
    use crate::audio::FRAME_SAMPLES;

    /// The call's audio on the system's defaults, and its microphone's
    /// frames as they arrive. `None` on a Mac with nothing to play on.
    fn open_on_defaults() -> Option<(CallAudio, Receiver<usize>)> {
        let (frames, arriving) = mpsc::channel();
        let sinks = CallAudioSinks {
            microphone: Box::new(move |frame| {
                let _sent = frames.send(frame.len());
            }),
            playback_opened: Box::new(|_| {}),
            playback_stopped: Box::new(|_| {}),
            capture_stopped: Box::new(|_| {}),
        };
        let chosen = Some(DeviceChoice::SystemDefault);
        match CallAudio::open(chosen, DeviceChoice::SystemDefault, sinks) {
            Ok(audio) => Some((audio, arriving)),
            Err(AudioError::NoOutput) => None,
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    #[ignore = "opens Apple's voice processing on the Mac's devices, which a headset switches modes for"]
    fn the_device_list_is_the_same_while_the_call_is_open() {
        let before = list_devices().unwrap();
        let Some((_audio, _frames)) = open_on_defaults() else {
            return;
        };
        assert_eq!(list_devices().unwrap(), before);
    }

    #[test]
    #[ignore = "opens Apple's voice processing on the Mac's devices, which a headset switches modes for"]
    fn the_microphones_frames_arrive_while_the_call_is_open() {
        let before = list_devices().unwrap();
        let Some((audio, frames)) = open_on_defaults() else {
            return;
        };
        if before.default_input.is_some() {
            let frame = frames.recv_timeout(Duration::from_secs(5));
            assert_eq!(frame, Ok(FRAME_SAMPLES));
        }
        drop(audio);
    }

    #[test]
    #[ignore = "opens Apple's voice processing on the Mac's devices, which a headset switches modes for"]
    fn a_call_that_stops_capturing_still_plays() {
        let Some((audio, _frames)) = open_on_defaults() else {
            return;
        };
        assert_eq!(audio.move_input(None), Ok(()));
        assert_eq!(audio.move_output(DeviceChoice::SystemDefault), Ok(()));
        assert_eq!(audio.move_input(Some(DeviceChoice::SystemDefault)), Ok(()));
    }
}
