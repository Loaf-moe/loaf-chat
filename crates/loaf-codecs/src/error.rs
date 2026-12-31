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
use crate::colour::{Colour, Matrix};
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
    /// VA-API's video processor did not convert a picture.
    #[cfg(target_os = "linux")]
    #[error("{0:#}")]
    VaApiConvert(VaApiEncodeError),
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
    /// The backend's encoder has no way to state the matrix in its stream.
    #[error("it cannot state {matrix} in its stream")]
    MatrixNotWritten {
        /// The matrix.
        matrix: Matrix,
    },
    /// The stream's pictures are not 8-bit 4:2:0, the one layout drawn.
    #[error("the pictures are not 8-bit 4:2:0")]
    NotEightBit420,
}

/// Why a pixel buffer is no picture that can be encoded or drawn.
#[cfg(target_os = "macos")]
#[derive(Debug, thiserror::Error)]
pub enum PixelBufferError {
    /// The pixel buffer is not NV12.
    #[error("the pixel buffer's format {format:#010x} is not NV12")]
    NotNv12 {
        /// The buffer's format, as its four characters.
        format: u32,
    },
    /// The buffer names no matrix for its luma and chroma.
    #[error("the pixel buffer names no colour matrix")]
    NoMatrix,
    /// The buffer names a matrix that nothing here draws.
    #[error("the pixel buffer's colour matrix {name} is not one that is drawn")]
    MatrixNotDrawn {
        /// The matrix, as CoreVideo describes it.
        name: String,
    },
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
    /// The picture's colour is not the one the encoder's stream states.
    #[error("the picture is {given}, and the encoder was opened for {opened}")]
    OtherColour {
        /// The colour the encoder was opened for.
        opened: Colour,
        /// The picture's colour.
        given: Colour,
    },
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
    /// The stream names a colour matrix that nothing here draws.
    #[error("the {codec} stream's colour matrix, number {matrix} in ITU-T H.273, is not one that is drawn")]
    MatrixNotDrawn {
        /// The codec.
        codec: Codec,
        /// The matrix's `MatrixCoefficients` number.
        matrix: u8,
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
