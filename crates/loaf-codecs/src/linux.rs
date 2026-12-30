//! The GPU's codecs on Linux. VA-API: H.264 encode and decode, and VP8,
//! VP9 and AV1 decode. An NVIDIA card's own: H.264 encode, and H.264, VP8,
//! VP9 and AV1 decode.

pub(crate) mod gpu_picture;
pub(crate) mod nvidia;
pub(crate) mod packed;
pub(crate) mod vaapi_converter;
pub(crate) mod vaapi_cros;
pub(crate) mod vaapi_h264;
