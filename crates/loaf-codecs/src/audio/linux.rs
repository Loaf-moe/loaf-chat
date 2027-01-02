//! A call's audio on Linux: two `PipeWire` streams on one thread, what is
//! played kept for the cleaner, and the microphone cut into frames.
//!
//! `PipeWire` follows the system's default by itself: a stream that
//! targets no node is moved when the default changes, and resampled to
//! whatever the device runs at.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::{Rc, Weak};
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use std::sync::mpsc::{SyncSender, sync_channel};

use kodecs_pipewire::core::{CoreRc, Listener};
use kodecs_pipewire::stream::{Direction as StreamDirection, Input, Output, StreamState};

use self::connection::{Connection, LoopThread, is_connection_lost, refused};
use self::devices::read_graph;
pub use self::devices::{DeviceWatch, list_devices};
use self::graph::{Graph, Tracking};
use self::streams::{Running, capture, play, stop_reason};
use super::devices::Direction;
use super::sinks::{CallAudioSinks, MicrophoneSink, OpenedSink, Stopped, StoppedSink};
use super::{AudioError, AudioOperation, Cleaner, DeviceChoice, FRAME_SAMPLES, FrameCutter, Mix, PLAYED_CHANNELS};

/// A connection to `PipeWire` and a thread that runs one.
mod connection;
/// The machine's devices and a watch on them.
mod devices;
/// The devices `PipeWire` has and what a choice resolves to.
mod graph;
/// The playback and capture streams.
mod streams;

/// The played samples that go with one frame of the microphone.
const PLAYED_FRAME: usize = FRAME_SAMPLES * PLAYED_CHANNELS;

/// The most played samples kept for the cleaner: 100 ms. Older ones are
/// dropped when nothing is captured.
const MOST_PLAYED_KEPT: usize = PLAYED_FRAME * 10;

/// How a move went.
type Moved = Result<(), AudioError>;

/// What a [`CallAudio`] asks of its thread.
enum Message {
    /// Capture from this from now, or from nothing.
    MoveInput(Option<DeviceChoice>, SyncSender<Moved>),
    /// Play on this from now.
    MoveOutput(DeviceChoice, SyncSender<Moved>),
}

/// A call's audio, open: it plays its mix and captures the microphone
/// until dropped.
pub struct CallAudio {
    /// What it plays.
    mix: Mix,
    /// The thread its streams run on.
    thread: LoopThread<Message>,
}

impl CallAudio {
    /// Opens a call's audio that plays on `output` and captures `input`,
    /// each frame of which `cleaner` cleans before `sinks` gets it. A
    /// microphone that can't be opened is said to `sinks`, and the call
    /// plays.
    ///
    /// # Errors
    ///
    /// [`AudioError::NoPipeWire`] when `PipeWire` can't be loaded or
    /// reached, [`AudioError::NoOutput`] when the machine has nothing to
    /// play on, and [`AudioError::Refused`] when `PipeWire` doesn't make
    /// the playback.
    pub fn open(
        input: Option<DeviceChoice>,
        output: DeviceChoice,
        cleaner: Box<dyn Cleaner>,
        sinks: CallAudioSinks,
    ) -> Result<Self, AudioError> {
        let mix = Mix::default();
        let played = mix.clone();
        let thread = LoopThread::start(
            "loaf-audio",
            AudioOperation::OpenOutput,
            move |connection| Engine::start(connection, played, input, output, cleaner, sinks),
            |engine, message| engine.take(message),
        )?;
        Ok(Self { mix, thread })
    }

    /// What it plays.
    #[must_use]
    pub fn mix(&self) -> Mix {
        self.mix.clone()
    }

    /// Captures from `input` from now, or from nothing. A microphone that
    /// can't be opened is said to the sinks, and the call plays.
    ///
    /// # Errors
    ///
    /// The call's audio is no longer running.
    pub fn move_input(&self, input: Option<DeviceChoice>) -> Result<(), AudioError> {
        self.ask(AudioOperation::OpenInput, |answer| Message::MoveInput(input, answer))
    }

    /// Plays on `output` from now. What was playing goes on when the new
    /// output can't be opened.
    ///
    /// # Errors
    ///
    /// The machine has no output, or `PipeWire` doesn't make the playback.
    pub fn move_output(&self, output: DeviceChoice) -> Result<(), AudioError> {
        self.ask(AudioOperation::OpenOutput, |answer| Message::MoveOutput(output, answer))
    }

    /// Sends the thread what `message` makes and waits for its answer.
    fn ask(&self, operation: AudioOperation, message: impl FnOnce(SyncSender<Moved>) -> Message) -> Moved {
        let (answer, answered) = sync_channel(1);
        let ended = || AudioError::Refused {
            operation,
            code: None,
            text: String::from("the call's audio thread has ended"),
        };
        if !self.thread.send(message(answer)) {
            return Err(ended());
        }
        answered.recv().map_err(|_ended| ended())?
    }
}

/// An open stream and the device it is on.
struct Open<D: StreamDirection> {
    /// The stream.
    _running: Running<D>,
    /// The device's name for people.
    device: String,
    /// Whether sound has flowed through it.
    has_flowed: Rc<Cell<bool>>,
}

/// The microphone's path from a captured batch to the sink.
struct Microphone {
    /// Cuts what is captured into frames.
    cutter: FrameCutter,
    /// Cleans each frame.
    cleaner: Box<dyn Cleaner>,
    /// Takes each cleaned frame.
    sink: MicrophoneSink,
    /// The played samples handed to the cleaner with a frame.
    reference: Vec<i16>,
}

/// What runs a call's audio on its thread.
struct Engine {
    /// This engine, for the streams' callbacks.
    this: Weak<Self>,
    /// The connection.
    core: CoreRc,
    /// The machine's devices.
    graph: Rc<RefCell<Graph>>,
    /// Keeps `graph` current.
    _tracking: Tracking,
    /// Hears of the connection being lost.
    loss_listener: RefCell<Option<Listener>>,
    /// What is played.
    mix: Mix,
    /// What was played last, for the cleaner: interleaved 16-bit samples.
    played: Rc<RefCell<VecDeque<i16>>>,
    /// The microphone's path.
    microphone: Rc<RefCell<Microphone>>,
    /// What the input was chosen as; `None` captures nothing.
    input: RefCell<Option<DeviceChoice>>,
    /// What the output was chosen as.
    output: RefCell<DeviceChoice>,
    /// The playback.
    playing: RefCell<Option<Open<Output>>>,
    /// The capture.
    capturing: RefCell<Option<Open<Input>>>,
    /// Told each device playback opens on.
    playback_opened: OpenedSink,
    /// Told when playback stopped for good.
    playback_stopped: StoppedSink,
    /// Told when capture stopped for good.
    capture_stopped: StoppedSink,
}

impl Engine {
    /// Reads the machine's devices and opens the playback, and the
    /// capture when an input was chosen.
    fn start(
        connection: &Connection,
        mix: Mix,
        input: Option<DeviceChoice>,
        output: DeviceChoice,
        cleaner: Box<dyn Cleaner>,
        sinks: CallAudioSinks,
    ) -> Result<Rc<Self>, AudioError> {
        let graph = Rc::new(RefCell::new(Graph::default()));
        let tracking = Tracking::start(&connection.registry, &graph, || {});
        read_graph(connection)?;
        let engine = Rc::new_cyclic(|this| Self {
            this: Weak::clone(this),
            core: connection.core.clone(),
            graph,
            _tracking: tracking,
            loss_listener: RefCell::new(None),
            mix,
            played: Rc::default(),
            microphone: Rc::new(RefCell::new(Microphone {
                cutter: FrameCutter::default(),
                cleaner,
                sink: sinks.microphone,
                reference: Vec::new(),
            })),
            input: RefCell::new(input),
            output: RefCell::new(output),
            playing: RefCell::new(None),
            capturing: RefCell::new(None),
            playback_opened: sinks.playback_opened,
            playback_stopped: sinks.playback_stopped,
            capture_stopped: sinks.capture_stopped,
        });
        engine.hear_loss();
        engine.open_playback()?;
        engine.open_capture_or_say();
        Ok(engine)
    }

    /// Does what `message` asks.
    fn take(&self, message: Message) {
        // Whoever asked waits for the answer, or has gone.
        match message {
            Message::MoveInput(input, answer) => {
                // The input already being captured goes on as it is.
                let is_captured = *self.input.borrow() == input && self.capturing.borrow().is_some();
                if !is_captured {
                    *self.input.borrow_mut() = input;
                    self.open_capture_or_say();
                }
                let _told = answer.send(Ok(()));
            }
            Message::MoveOutput(output, answer) => {
                let was = self.output.replace(output);
                let moved = self.open_playback();
                if moved.is_err() {
                    *self.output.borrow_mut() = was;
                }
                let _told = answer.send(moved);
            }
        }
    }

    /// Says both directions stopped when the connection to `PipeWire` is
    /// lost.
    fn hear_loss(&self) {
        let this = Weak::clone(&self.this);
        let listener = self
            .core
            .add_listener_local()
            .error(move |id, _, res, message| {
                let Some(engine) = this.upgrade() else {
                    return;
                };
                if !is_connection_lost(id, res) {
                    return;
                }
                let error = AudioError::NoPipeWire {
                    text: String::from(message),
                };
                let playing = engine.playing.take();
                let capturing = engine.capturing.take();
                if let Some(open) = playing {
                    (engine.playback_stopped)(Stopped {
                        device: open.device,
                        error: error.clone(),
                    });
                }
                if let Some(open) = capturing {
                    (engine.capture_stopped)(Stopped {
                        device: open.device,
                        error,
                    });
                }
            })
            .register();
        *self.loss_listener.borrow_mut() = Some(listener);
    }

    /// Opens the playback on what the output's choice resolves to, in
    /// place of the one that was open, which goes on when this fails.
    fn open_playback(&self) -> Result<(), AudioError> {
        let target = self
            .graph
            .borrow()
            .target(&self.output.borrow(), Direction::Output)
            .ok_or(AudioError::NoOutput)?;
        let has_flowed = Rc::new(Cell::new(false));
        let (mix, played) = (self.mix.clone(), Rc::clone(&self.played));
        let (this, flowed) = (Weak::clone(&self.this), Rc::clone(&has_flowed));
        let running = play(
            &self.core,
            target.node.as_deref(),
            move |out| {
                mix.fill(out);
                keep_played(&mut played.borrow_mut(), out);
            },
            move |now| {
                if matches!(now, StreamState::Streaming) {
                    flowed.set(true);
                }
                if let (Some(reason), Some(engine)) = (stop_reason(&now), this.upgrade()) {
                    engine.take_playback_stop(reason);
                }
            },
        )
        .map_err(|text| refused(AudioOperation::OpenOutput, text))?;
        (self.playback_opened)(&target.description);
        *self.playing.borrow_mut() = Some(Open {
            _running: running,
            device: target.description,
            has_flowed,
        });
        Ok(())
    }

    /// Takes in that `PipeWire` stopped the playback for `reason`: it is
    /// opened again once when sound had flowed, and said to have stopped
    /// otherwise or when that fails.
    fn take_playback_stop(&self, reason: String) {
        let Some(was) = self.playing.take() else {
            return;
        };
        let mut error = AudioError::Refused {
            operation: AudioOperation::StartStream,
            code: None,
            text: reason,
        };
        if was.has_flowed.get() {
            match self.open_playback() {
                Ok(()) => return,
                Err(again) => error = again,
            }
        }
        (self.playback_stopped)(Stopped {
            device: was.device,
            error,
        });
    }

    /// Opens the capture on what the input's choice resolves to, in place
    /// of the one that was open; with no input chosen, closes it.
    fn open_capture(&self) -> Result<(), AudioError> {
        drop(self.capturing.take());
        let Some(choice) = self.input.borrow().clone() else {
            return Ok(());
        };
        let target = self
            .graph
            .borrow()
            .target(&choice, Direction::Input)
            .ok_or(AudioError::NoInput)?;
        let has_flowed = Rc::new(Cell::new(false));
        let (microphone, played) = (Rc::clone(&self.microphone), Rc::clone(&self.played));
        let (this, flowed) = (Weak::clone(&self.this), Rc::clone(&has_flowed));
        let running = capture(
            &self.core,
            target.node.as_deref(),
            move |samples| microphone.borrow_mut().take(samples, &mut played.borrow_mut()),
            move |now| {
                if matches!(now, StreamState::Streaming) {
                    flowed.set(true);
                }
                if let (Some(reason), Some(engine)) = (stop_reason(&now), this.upgrade()) {
                    engine.take_capture_stop(reason);
                }
            },
        )
        .map_err(|text| refused(AudioOperation::OpenInput, text))?;
        *self.capturing.borrow_mut() = Some(Open {
            _running: running,
            device: target.description,
            has_flowed,
        });
        Ok(())
    }

    /// Opens the capture, and says so when it can't be opened.
    fn open_capture_or_say(&self) {
        if let Err(error) = self.open_capture() {
            (self.capture_stopped)(Stopped {
                device: String::new(),
                error,
            });
        }
    }

    /// Takes in that `PipeWire` stopped the capture for `reason`, as
    /// [`Self::take_playback_stop`] does for the playback.
    fn take_capture_stop(&self, reason: String) {
        let Some(was) = self.capturing.take() else {
            return;
        };
        let mut error = AudioError::Refused {
            operation: AudioOperation::StartStream,
            code: None,
            text: reason,
        };
        if was.has_flowed.get() {
            match self.open_capture() {
                Ok(()) => return,
                Err(again) => error = again,
            }
        }
        (self.capture_stopped)(Stopped {
            device: was.device,
            error,
        });
    }
}

impl Microphone {
    /// Cuts `samples` into frames, cleans each against the latest samples
    /// that were `played`, 10 ms for each frame, and hands it on.
    fn take(&mut self, samples: &[i16], played: &mut VecDeque<i16>) {
        let Self {
            cutter,
            cleaner,
            sink,
            reference,
        } = self;
        // What was played before the frames in `samples` were captured is
        // older than any echo in them.
        let goes_with = cutter.completes(samples.len()).saturating_mul(PLAYED_FRAME);
        drop(played.drain(..played.len().saturating_sub(goes_with)));
        cutter.cut(samples, |frame| {
            reference.clear();
            reference.extend(played.drain(..PLAYED_FRAME.min(played.len())));
            // Where nothing was played there was silence.
            reference.resize(PLAYED_FRAME, 0);
            let mut cleaned = *frame;
            cleaner.clean(&mut cleaned, reference);
            sink(&cleaned);
        });
    }
}

/// Keeps the interleaved samples `out`, as 16-bit samples, at the end of
/// what was `played`, dropping the oldest past [`MOST_PLAYED_KEPT`].
fn keep_played(played: &mut VecDeque<i16>, out: &[f32]) {
    played.extend(out.iter().copied().map(sixteen_bit));
    let over = played.len().saturating_sub(MOST_PLAYED_KEPT);
    drop(played.drain(..over));
}

/// `sample`, where 1 is full scale, as a 16-bit sample.
#[expect(
    clippy::float_arithmetic,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a sample held within full scale, times an i16's range"
)]
fn sixteen_bit(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec;
    use std::sync::mpsc;

    use super::*;

    /// A cleaner that takes what was played out of the microphone's first
    /// samples, so a test sees which played samples came with a frame.
    struct Subtracting;

    impl Cleaner for Subtracting {
        fn clean(&mut self, microphone: &mut [i16; FRAME_SAMPLES], played: &mut [i16]) {
            for (sample, played) in microphone.iter_mut().zip(played) {
                *sample = sample.saturating_sub(*played);
            }
        }
    }

    /// A microphone that sends each frame's first sample to what it
    /// returns.
    fn microphone() -> (Microphone, mpsc::Receiver<i16>) {
        let (frames, sent) = mpsc::channel();
        let microphone = Microphone {
            cutter: FrameCutter::default(),
            cleaner: Box::new(Subtracting),
            sink: Box::new(move |frame| {
                let _sent = frames.send(frame[0]);
            }),
            reference: Vec::new(),
        };
        (microphone, sent)
    }

    #[test]
    fn a_frame_is_cleaned_against_what_was_played_with_it() {
        let (mut microphone, sent) = microphone();
        let mut played = VecDeque::new();
        keep_played(&mut played, &vec![0.5; PLAYED_FRAME]);

        microphone.take(&[20_000; FRAME_SAMPLES], &mut played);
        microphone.take(&[20_000; FRAME_SAMPLES], &mut played);

        // Half of full scale was played with the first frame, and nothing
        // with the second.
        assert_eq!(sent.try_recv().unwrap(), 20_000 - sixteen_bit(0.5));
        assert_eq!(sent.try_recv().unwrap(), 20_000);
    }

    #[test]
    fn a_frame_is_cleaned_against_the_latest_that_was_played() {
        let (mut microphone, sent) = microphone();
        let mut played = VecDeque::new();
        // Played while nothing was captured, then the 10 ms just played.
        keep_played(&mut played, &vec![0.25; PLAYED_FRAME * 3]);
        keep_played(&mut played, &vec![0.5; PLAYED_FRAME]);

        microphone.take(&[20_000; FRAME_SAMPLES], &mut played);

        assert_eq!(sent.try_recv().unwrap(), 20_000 - sixteen_bit(0.5));
        assert!(played.is_empty());
    }

    #[test]
    fn played_samples_nobody_captures_are_kept_for_a_tenth_of_a_second() {
        let mut played = VecDeque::new();

        keep_played(&mut played, &vec![0.25; MOST_PLAYED_KEPT]);
        keep_played(&mut played, &vec![1.5; PLAYED_FRAME]);

        assert_eq!(played.len(), MOST_PLAYED_KEPT);
        assert_eq!(played.back().copied(), Some(i16::MAX));
        assert_eq!(played.front().copied(), Some(sixteen_bit(0.25)));
    }

    #[test]
    #[ignore = "needs PipeWire running with an output"]
    fn the_machine_lists_its_default_among_its_devices() {
        let devices = list_devices().unwrap();

        let default = devices.default_output.unwrap();
        assert!(devices.outputs.contains(&default));
    }

    #[test]
    #[ignore = "needs PipeWire running with an output and a microphone"]
    fn the_microphones_frames_arrive_while_the_call_is_open() {
        /// A cleaner that leaves the microphone as captured.
        struct Untouched;
        impl Cleaner for Untouched {
            fn clean(&mut self, _microphone: &mut [i16; FRAME_SAMPLES], _played: &mut [i16]) {}
        }
        let (frames, sent) = mpsc::channel();
        let sinks = CallAudioSinks {
            microphone: Box::new(move |frame| {
                let _sent = frames.send(frame.len());
            }),
            playback_opened: Box::new(|_| {}),
            playback_stopped: Box::new(|_| {}),
            capture_stopped: Box::new(|_| {}),
        };

        let audio = CallAudio::open(
            Some(DeviceChoice::SystemDefault),
            DeviceChoice::SystemDefault,
            Box::new(Untouched),
            sinks,
        )
        .unwrap();

        assert_eq!(sent.recv().unwrap(), FRAME_SAMPLES);
        drop(audio);
    }
}
