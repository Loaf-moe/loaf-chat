//! A call's audio: the machine's devices, the mix that is played, and the
//! microphone's frames. Nothing here knows of a call's network or of who
//! is in it.

mod cleaner;
mod devices;
mod error;
#[cfg(target_os = "macos")]
mod following;
mod frames;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod mix;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod sinks;

pub use cleaner::Cleaner;
pub use devices::{AudioDevices, DeviceChoice, resolve};
pub use error::{AudioError, AudioOperation};
pub use frames::{FrameCutter, first_channel};
#[cfg(target_os = "linux")]
pub use linux::{CallAudio, DeviceWatch, list_devices};
#[cfg(target_os = "macos")]
pub use macos::{CallAudio, DeviceWatch, list_devices};
pub use mix::{Mix, TrackId};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use sinks::{CallAudioSinks, MicrophoneSink, OpenedSink, Stopped, StoppedSink};

/// The rate of every sample that crosses this module's edge, in hertz.
pub const SAMPLE_RATE: u32 = 48_000;

/// The samples in one frame of the microphone: 10 ms, one channel.
pub const FRAME_SAMPLES: usize = 480;

/// The channels of what is played, interleaved.
pub const PLAYED_CHANNELS: usize = 2;
