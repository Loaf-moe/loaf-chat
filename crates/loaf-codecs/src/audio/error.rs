//! Why a call's audio could not be listed, opened or kept running.

use alloc::string::String;
use core::fmt;

/// What was being done with the system's audio when it refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioOperation {
    /// Reading the machine's audio devices.
    ListDevices,
    /// Asking to be told when the devices change.
    WatchDevices,
    /// Opening the device that is captured from.
    OpenInput,
    /// Opening the device that is played on.
    OpenOutput,
    /// Starting a stream that was opened.
    StartStream,
    /// Setting the format samples cross in.
    SetFormat,
    /// Setting how far other sound is lowered during a call.
    SetDucking,
}

impl fmt::Display for AudioOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ListDevices => "list the audio devices",
            Self::WatchDevices => "watch the audio devices",
            Self::OpenInput => "open the microphone",
            Self::OpenOutput => "open the audio output",
            Self::StartStream => "start the audio",
            Self::SetFormat => "set the audio format",
            Self::SetDucking => "set how other sound is lowered",
        })
    }
}

/// Why a call's audio could not do its work.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AudioError {
    /// The machine has no device to capture from.
    #[error("this computer has no microphone")]
    NoInput,
    /// The machine has no device to play on.
    #[error("this computer has no audio output")]
    NoOutput,
    /// The system doesn't let Loaf capture the microphone.
    #[error("the system refused access to the microphone")]
    MicrophoneAccessRefused,
    /// No PipeWire to connect to, with what connecting said.
    #[error("PipeWire isn't running on this computer: {text}")]
    NoPipeWire {
        /// PipeWire's own words.
        text: String,
    },
    /// The system refused an operation, with its code and text kept whole.
    #[error("the system couldn't {operation}: {}", Refusal { code: *code, text })]
    Refused {
        /// What was being done.
        operation: AudioOperation,
        /// The system's code, where it gives one.
        code: Option<i32>,
        /// The system's own words.
        text: String,
    },
}

/// A refusal's text, followed by its code when it has one.
struct Refusal<'error> {
    /// The system's code.
    code: Option<i32>,
    /// The system's own words.
    text: &'error str,
}

impl fmt::Display for Refusal<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(code) => write!(f, "{} ({code})", self.text),
            None => f.write_str(self.text),
        }
    }
}
