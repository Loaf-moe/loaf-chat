//! Why an encoder or a decoder could not do its work.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use std::io;

#[cfg(target_os = "linux")]
use kodecs_nvenc::cuda::Error as CudaError;
#[cfg(target_os = "linux")]
use kodecs_nvenc::decode::Error as NvidiaDecodeError;
#[cfg(target_os = "linux")]
use kodecs_nvenc::encode::Error as NvidiaEncodeError;
#[cfg(target_os = "linux")]
use kodecs_vaapi::Error as VaApiEncodeError;
#[cfg(target_os = "linux")]
use kodecs_vaapi::decode::DecodeError as VaApiDecodeError;

use crate::backend::BackendName;
use crate::picture::Codec;

/// A backend's own error, kept whole.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// A device or a library the backend needs could not be opened or
    /// used.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The software H.264 codec's error.
    #[error("{0}")]
    SoftwareH264(#[from] kodecs_h264::Error),
    /// libvpx's error.
    #[error(transparent)]
    Vpx(#[from] vpx_rs::Error),
    /// dav1d's error.
    #[error(transparent)]
    Dav1d(#[from] dav1d::Error),
    /// The backend has no decoder for the codec.
    #[error("it has no {codec} decoder")]
    NotOffered {
        /// The codec.
        codec: Codec,
    },
    /// VideoToolbox's error.
    #[cfg(target_os = "macos")]
    #[error(transparent)]
    VideoToolbox(#[from] videotoolbox::VTError),
    /// A CoreMedia or CoreVideo call failed.
    #[cfg(target_os = "macos")]
    #[error("{call} failed with status {status}")]
    Os {
        /// The call.
        call: &'static str,
        /// The `OSStatus` it gave.
        status: i32,
    },
    /// The picture is not in a pixel buffer on a surface, which
    /// VideoToolbox encodes from.
    #[cfg(target_os = "macos")]
    #[error("the picture is not in a pixel buffer on a surface")]
    NotOnASurface,
    /// The pixel buffer is not NV12.
    #[cfg(target_os = "macos")]
    #[error("the pixel buffer's format {format:#010x} is not NV12")]
    NotNv12 {
        /// The buffer's format, as its four characters.
        format: u32,
    },
    /// A sample ends before a unit its lengths count.
    #[cfg(target_os = "macos")]
    #[error("an encoded sample ends inside a unit")]
    TruncatedSample,
    /// VA-API could not be opened or set up for the codec.
    #[cfg(target_os = "linux")]
    #[error("{0:#}")]
    VaApi(#[from] anyhow::Error),
    /// VA-API's encoder failed on a picture.
    #[cfg(target_os = "linux")]
    #[error("{0:#}")]
    VaApiEncode(#[from] VaApiEncodeError),
    /// VA-API's video processor refused or failed a conversion.
    #[cfg(target_os = "linux")]
    #[error("VA-API's video processor: {0:#}")]
    VideoProcessor(#[source] VaApiEncodeError),
    /// VA-API's decoder failed on a frame.
    #[cfg(target_os = "linux")]
    #[error("{0:#}")]
    VaApiDecode(#[from] VaApiDecodeError),
    /// The NVIDIA driver is missing, or failed to open the card or move a
    /// picture to or from it.
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    Cuda(#[from] CudaError),
    /// The NVIDIA encoder could not be opened or failed on a picture.
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    NvidiaEncode(#[from] NvidiaEncodeError),
    /// The NVIDIA decoder could not be opened or failed on a frame.
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    NvidiaDecode(#[from] NvidiaDecodeError),
    /// The driver exported a decoded picture in a layout no renderer here
    /// imports.
    #[cfg(target_os = "linux")]
    #[error("the decoded picture is exported as {buffers} buffers and {planes} planes, not one buffer of two planes")]
    GpuLayout {
        /// How many buffers hold the picture.
        buffers: usize,
        /// How many planes the picture has.
        planes: usize,
    },
    /// An RGB picture's row is longer than the pitch its buffer gives a
    /// row.
    #[cfg(target_os = "linux")]
    #[error("an RGB picture's row is {row} bytes, longer than its buffer's pitch of {pitch}")]
    RgbRowTooLong {
        /// The buffer's bytes from one row's start to the next's.
        pitch: u32,
        /// The bytes a row of the picture takes.
        row: u32,
    },
    /// The picture is on the GPU, and the encoder reads pictures in memory.
    #[cfg(target_os = "linux")]
    #[error("the picture is on the GPU, and this encoder reads pictures in memory")]
    NotInMemory,
    /// The stream's pictures are not 8-bit 4:2:0, the one layout drawn.
    #[error("the pictures are not 8-bit 4:2:0")]
    NotEightBit420,
}

/// A backend that failed, and how.
#[derive(Debug, thiserror::Error)]
#[error("{backend}: {error}")]
pub struct BackendFailure {
    /// The backend.
    pub backend: BackendName,
    /// Its error.
    #[source]
    pub error: BackendError,
}

/// Why nothing was encoded.
#[derive(Debug, thiserror::Error)]
pub enum EncoderError {
    /// No backend, software included, opened an encoder.
    #[error("no encoder could be opened{}", listed(tried))]
    NoEncoder {
        /// Every backend tried, in order.
        tried: Vec<BackendFailure>,
    },
    /// The encoder failed and no other backend took its place.
    #[error(transparent)]
    Failed(BackendFailure),
}

/// Why nothing was decoded.
#[derive(Debug, thiserror::Error)]
pub enum DecoderError {
    /// No backend, software included, opened a decoder of the codec.
    #[error("no {codec} decoder could be opened{}", listed(tried))]
    NoDecoder {
        /// The codec.
        codec: Codec,
        /// Every backend tried, in order.
        tried: Vec<BackendFailure>,
    },
    /// The decoder failed and no other backend took its place.
    #[error(transparent)]
    Failed(BackendFailure),
    /// The bytes are not a frame of the codec.
    #[error("the frame is not {codec}")]
    Malformed {
        /// The codec the frame was said to be.
        codec: Codec,
    },
}

/// The failures of `tried` as the end of a sentence: empty when nothing
/// was tried.
fn listed(tried: &[BackendFailure]) -> String {
    let failures: Vec<String> = tried.iter().map(ToString::to_string).collect();
    if failures.is_empty() {
        String::new()
    } else {
        format!(": {}", failures.join("; "))
    }
}
