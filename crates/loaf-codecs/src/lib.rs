//! Loaf's video encoders and decoders. Each is opened on the machine's
//! hardware where it has any for the codec, and in software where it has
//! none. Nothing here knows of a call, a window or a network.

extern crate alloc;

mod annex_b;
#[cfg(target_os = "macos")]
mod avcc;
mod backend;
mod decoder;
mod encoder;
mod error;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod picture;
#[cfg(test)]
mod samples;
mod software;

pub use backend::BackendName;
pub use decoder::{Decoded, Decoder};
pub use encoder::{EncodedFrame, Encoder, EncoderConfig, FrameKind, Keyframe};
pub use error::{BackendError, BackendFailure, DecoderError, EncoderError};
#[cfg(target_os = "linux")]
pub use linux::gpu_picture::{GpuNv12Picture, GpuPlane, GpuRgbPicture, RgbLayout};
#[cfg(target_os = "linux")]
pub use linux::preview::Previewer;
#[cfg(target_os = "linux")]
pub use linux::vaapi_h264::{NoGpuRgbEncoder, gpu_rgb_encoding};
#[cfg(target_os = "macos")]
pub use macos::bridge::PixelBuffer;
pub use picture::{
    Bitrate, CapturedPicture, Codec, DecodedPicture, FrameRate, I420Picture, Nv12Picture, Plane, Size, Timestamp,
};
