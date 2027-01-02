//! Loaf's video encoders and decoders, and a call's audio devices. Each
//! encoder and decoder is opened on the machine's hardware where it has any
//! for the codec, and in software where it has none. Nothing here knows of
//! a call, a window or a network.

extern crate alloc;

mod annex_b;
pub mod audio;
mod av1_header;
#[cfg(target_os = "macos")]
mod avcc;
mod backend;
mod bits;
mod colour;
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
mod stream_colour;
mod vp9_header;

pub use backend::BackendName;
pub use colour::{Colour, Matrix, Range};
pub use decoder::{Decoded, Decoder};
pub use encoder::{EncodedFrame, Encoder, EncoderConfig, FrameKind, Keyframe};
#[cfg(target_os = "macos")]
pub use error::PixelBufferError;
pub use error::{BackendError, BackendFailure, DecoderError, EncoderError};
#[cfg(target_os = "linux")]
pub use linux::gpu_picture::{DrmFormat, GpuNv12Picture, GpuPicture, GpuPlane};
#[cfg(target_os = "linux")]
pub use linux::vaapi_converter::GpuConverter;
#[cfg(target_os = "macos")]
pub use macos::bridge::PixelBuffer;
#[cfg(target_os = "macos")]
pub use macos::encoder::HARDWARE_ENCODED_SIDE;
pub use picture::{
    Bitrate, CapturedPicture, Codec, DecodedPicture, FrameRate, I420Picture, Nv12Picture, Plane, Size, Timestamp,
};
