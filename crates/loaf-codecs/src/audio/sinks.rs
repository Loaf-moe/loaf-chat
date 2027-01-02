//! Where a call's audio hands what it captures and what it has to say.

use alloc::boxed::Box;
use alloc::string::String;

use super::{AudioError, FRAME_SAMPLES};

/// A direction of a call's audio that stopped and was not opened again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// The name of the device it was on; empty when there was none.
    pub device: String,
    /// Why it stopped.
    pub error: AudioError,
}

/// Given each cleaned 10 ms frame of the microphone.
pub type MicrophoneSink = Box<dyn FnMut(&[i16; FRAME_SAMPLES]) + Send>;

/// Told of a direction that stopped.
pub type StoppedSink = Box<dyn Fn(Stopped) + Send>;

/// Told the name of the device playback opened on.
pub type OpenedSink = Box<dyn Fn(&str) + Send>;

/// What a call's audio calls as it runs.
pub struct CallAudioSinks {
    /// Called on a thread of this crate's, never on the system's audio
    /// thread.
    pub microphone: MicrophoneSink,
    /// Playback opened on a device: at first, after a move, and each time
    /// it is opened again.
    pub playback_opened: OpenedSink,
    /// Playback stopped and could not be opened again.
    pub playback_stopped: StoppedSink,
    /// Capture stopped and could not be opened again. The call still
    /// plays.
    pub capture_stopped: StoppedSink,
}
