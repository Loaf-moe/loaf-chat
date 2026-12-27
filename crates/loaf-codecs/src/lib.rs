//! Loaf's video encoders and decoders. Each is opened on the machine's
//! hardware where it has any for the codec, and in software where it has
//! none. Nothing here knows of a call, a window or a network.

extern crate alloc;

mod annex_b;
mod backend;
mod decoder;
mod encoder;
mod error;
mod picture;
#[cfg(test)]
mod samples;
mod software;

pub use backend::BackendName;
pub use decoder::{Decoded, Decoder};
pub use encoder::{EncodedFrame, Encoder, EncoderConfig, FrameKind, Keyframe};
pub use error::{BackendError, BackendFailure, DecoderError, EncoderError};
pub use picture::{
    Bitrate, CapturedPicture, Codec, DecodedPicture, FrameRate, I420Picture, Nv12Picture, Plane, Size, Timestamp,
};
