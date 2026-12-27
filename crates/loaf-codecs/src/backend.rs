//! Which machinery an encoder or a decoder runs on.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use crate::encoder::{EncodedFrame, EncoderConfig, Keyframe};
use crate::error::BackendError;
use crate::picture::{Bitrate, CapturedPicture, Codec, DecodedPicture, Timestamp};

/// The machinery an encoder or a decoder runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendName {
    /// macOS's `VideoToolbox`.
    VideoToolbox,
    /// The GPU's own codecs on Linux, through VA-API.
    VaApi,
    /// An NVIDIA card's codecs (NVENC and its decoder).
    Nvidia,
    /// The processor, with no hardware codec.
    Software,
}

impl fmt::Display for BackendName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::VideoToolbox => "VideoToolbox",
            Self::VaApi => "VA-API",
            Self::Nvidia => "NVIDIA",
            Self::Software => "software",
        })
    }
}

/// One open encoder of a backend.
pub(crate) trait EncoderBackend {
    /// Encodes `picture` into one access unit, a keyframe when `keyframe`
    /// forces one.
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<EncodedFrame, BackendError>;

    /// Aims the frames that follow at `bitrate`.
    fn set_bitrate(&mut self, bitrate: Bitrate) -> Result<(), BackendError>;
}

/// One open decoder of a backend.
pub(crate) trait DecoderBackend {
    /// Decodes one access unit shown at `at`; `None` while the decoder has
    /// no picture to give yet.
    fn decode(&mut self, access_unit: &[u8], at: Timestamp) -> Result<Option<DecodedPicture>, DecodeFailure>;
}

/// Why a backend decoded nothing from an access unit.
#[derive(Debug)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the first backend arrives with the software decoder")
)]
pub(crate) enum DecodeFailure {
    /// The bytes are not a frame of the codec; the decoder still works.
    Malformed,
    /// The decoder itself failed.
    Backend(BackendError),
}

/// Opens an encoder of one backend.
type OpenEncoder = dyn Fn(&EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError>;

/// Opens a decoder of one backend.
type OpenDecoder = dyn Fn(Codec) -> Result<Box<dyn DecoderBackend>, BackendError>;

/// A backend an encoder may be opened on.
pub(crate) struct EncoderOpener {
    /// The backend.
    name: BackendName,
    /// Opens an encoder of it.
    open: Box<OpenEncoder>,
}

impl EncoderOpener {
    /// The backend `name`, opened by `open`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the first backend arrives with the software encoder")
    )]
    pub(crate) fn new(
        name: BackendName,
        open: impl Fn(&EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError> + 'static,
    ) -> Self {
        Self {
            name,
            open: Box::new(open),
        }
    }

    /// The backend.
    pub(crate) const fn name(&self) -> BackendName {
        self.name
    }

    /// Opens an encoder of this backend for `config`.
    pub(crate) fn open(&self, config: &EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError> {
        (self.open)(config)
    }
}

/// A backend a decoder may be opened on.
pub(crate) struct DecoderOpener {
    /// The backend.
    name: BackendName,
    /// Opens a decoder of it.
    open: Box<OpenDecoder>,
}

impl DecoderOpener {
    /// The backend `name`, opened by `open`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the first backend arrives with the software decoder")
    )]
    pub(crate) fn new(
        name: BackendName,
        open: impl Fn(Codec) -> Result<Box<dyn DecoderBackend>, BackendError> + 'static,
    ) -> Self {
        Self {
            name,
            open: Box::new(open),
        }
    }

    /// The backend.
    pub(crate) const fn name(&self) -> BackendName {
        self.name
    }

    /// Opens a decoder of this backend for `codec`.
    pub(crate) fn open(&self, codec: Codec) -> Result<Box<dyn DecoderBackend>, BackendError> {
        (self.open)(codec)
    }
}

/// The backends an encoder is opened on here, best first.
pub(crate) const fn encoders() -> Vec<EncoderOpener> {
    Vec::new()
}

/// The backends a decoder of `codec` is opened on here, best first.
pub(crate) const fn decoders(_codec: Codec) -> Vec<DecoderOpener> {
    Vec::new()
}
