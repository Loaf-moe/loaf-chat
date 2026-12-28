//! Which machinery an encoder or a decoder runs on.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::encoder::{EncodedFrame, EncoderConfig, Keyframe};
use crate::error::BackendError;
#[cfg(target_os = "linux")]
use crate::linux::nvidia::{NvidiaDecoder, NvidiaEncoder};
#[cfg(target_os = "linux")]
use crate::linux::vaapi_cros::VaApiCrosDecoder;
#[cfg(target_os = "linux")]
use crate::linux::vaapi_h264::{VaApiH264Decoder, VaApiH264Encoder};
#[cfg(target_os = "macos")]
use crate::macos::decoder::VideoToolboxDecoder;
#[cfg(target_os = "macos")]
use crate::macos::encoder::VideoToolboxEncoder;
use crate::picture::{Bitrate, CapturedPicture, Codec, DecodedPicture, Timestamp};
use crate::software::av1::Av1Decoder;
use crate::software::h264::{SoftwareDecoder, SoftwareEncoder};
use crate::software::vpx::VpxDecoder;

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
    /// forces one; `None` when the encoder dropped the picture to hold its
    /// bitrate.
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError>;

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
pub(crate) fn encoders() -> Vec<EncoderOpener> {
    let software = EncoderOpener::new(BackendName::Software, SoftwareEncoder::open_backend);
    #[cfg(target_os = "macos")]
    let openers = vec![
        EncoderOpener::new(BackendName::VideoToolbox, VideoToolboxEncoder::open_backend),
        software,
    ];
    #[cfg(target_os = "linux")]
    let openers = vec![
        EncoderOpener::new(BackendName::VaApi, VaApiH264Encoder::open_backend),
        EncoderOpener::new(BackendName::Nvidia, NvidiaEncoder::open_backend),
        software,
    ];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let openers = vec![software];
    openers
}

/// The backends a decoder of `codec` is opened on here, best first.
pub(crate) fn decoders(codec: Codec) -> Vec<DecoderOpener> {
    let software = match codec {
        Codec::H264 => DecoderOpener::new(BackendName::Software, |_| Ok(SoftwareDecoder::open_backend())),
        Codec::Vp8 | Codec::Vp9 => DecoderOpener::new(BackendName::Software, VpxDecoder::open_backend),
        Codec::Av1 => DecoderOpener::new(BackendName::Software, |_| Av1Decoder::open_backend()),
    };
    // VideoToolbox has no VP8 decoder.
    #[cfg(target_os = "macos")]
    let openers = match codec {
        Codec::Vp8 => vec![software],
        Codec::H264 | Codec::Vp9 | Codec::Av1 => vec![
            DecoderOpener::new(BackendName::VideoToolbox, VideoToolboxDecoder::open_backend),
            software,
        ],
    };
    #[cfg(target_os = "linux")]
    let openers = vec![
        match codec {
            Codec::H264 => DecoderOpener::new(BackendName::VaApi, |_| VaApiH264Decoder::open_backend()),
            Codec::Vp8 | Codec::Vp9 | Codec::Av1 => {
                DecoderOpener::new(BackendName::VaApi, VaApiCrosDecoder::open_backend)
            }
        },
        DecoderOpener::new(BackendName::Nvidia, NvidiaDecoder::open_backend),
        software,
    ];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let openers = vec![software];
    openers
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod macos_tests {
    use super::*;

    /// The backends a decoder of `codec` is opened on, in order.
    fn decoder_names(codec: Codec) -> Vec<BackendName> {
        decoders(codec).iter().map(DecoderOpener::name).collect()
    }

    #[test]
    fn videotoolbox_is_tried_before_software() {
        let hardware_first = [BackendName::VideoToolbox, BackendName::Software];

        let encoder_names: Vec<_> = encoders().iter().map(EncoderOpener::name).collect();

        assert_eq!(encoder_names, hardware_first);
        for codec in [Codec::H264, Codec::Vp9, Codec::Av1] {
            assert_eq!(decoder_names(codec), hardware_first, "{codec}");
        }
    }

    #[test]
    fn vp8_is_decoded_in_software_alone() {
        assert_eq!(decoder_names(Codec::Vp8), [BackendName::Software]);
    }
}
