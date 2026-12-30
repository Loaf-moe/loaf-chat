//! The sample streams under `tests/samples`, for the decoders' tests.

use alloc::vec;
use alloc::vec::Vec;

#[cfg(target_os = "linux")]
use crate::backend::EncoderBackend as _;
#[cfg(target_os = "linux")]
use crate::encoder::{EncodedFrame, EncoderConfig, Keyframe};
#[cfg(target_os = "linux")]
use crate::picture::{Bitrate, FrameRate};
use crate::picture::{CapturedPicture, I420Picture, Nv12Picture, Plane, Size};
#[cfg(target_os = "linux")]
use crate::software::h264::SoftwareEncoder;

/// Five frames of VP8.
pub(crate) const VP8: &[u8] = include_bytes!("../tests/samples/vp8.ivf");
/// Five frames of VP9.
pub(crate) const VP9: &[u8] = include_bytes!("../tests/samples/vp9.ivf");
/// Five frames of AV1.
pub(crate) const AV1: &[u8] = include_bytes!("../tests/samples/av1.ivf");

/// How many frames each sample holds.
pub(crate) const FRAMES: usize = 5;

/// The frames of an IVF file: after its 32-byte header, each frame follows
/// a 12-byte header that starts with the frame's length.
pub(crate) fn frames(ivf: &[u8]) -> Vec<&[u8]> {
    let mut rest = &ivf[32..];
    let mut found = Vec::new();
    while let Some((header, after)) = rest.split_at_checked(12) {
        // The length is written least significant byte first.
        let length = header[..4]
            .iter()
            .rev()
            .fold(0_u32, |length, byte| (length << 8_u32) | u32::from(*byte));
        let (frame, following) = after.split_at(usize::try_from(length).unwrap());
        found.push(frame);
        rest = following;
    }
    found
}

/// A picture whose brightness rises from left to right and moves one
/// step each `frame`, with flat chroma.
#[expect(
    clippy::arithmetic_side_effects,
    clippy::integer_division,
    clippy::integer_division_remainder_used,
    reason = "small numbers that make a test picture"
)]
pub(crate) fn gradient(size: Size, frame: u32) -> CapturedPicture {
    let (width, height) = (size.width(), size.height());
    let luma: Vec<u8> = (0..height)
        .flat_map(|_| (0..width).map(move |x| u8::try_from((x * 200 / width + frame * 3) % 220 + 16).unwrap()))
        .collect();
    let chroma = vec![128; usize::try_from(width * height / 2).unwrap()];
    CapturedPicture::Nv12(
        Nv12Picture::new(size, Plane::new(luma.into(), width), Plane::new(chroma.into(), width)).unwrap(),
    )
}

/// The mean of the picture's luma samples.
pub(crate) fn mean_luma(picture: &I420Picture) -> f64 {
    mean_of(picture.luma(), picture.size())
}

/// The mean of the samples of `plane` that lie inside `size`.
#[expect(
    clippy::arithmetic_side_effects,
    clippy::cast_precision_loss,
    clippy::as_conversions,
    clippy::float_arithmetic,
    reason = "the mean of a few thousand bytes"
)]
pub(crate) fn mean_of(plane: &Plane, size: Size) -> f64 {
    let width = usize::try_from(size.width()).unwrap();
    let rows = usize::try_from(size.height()).unwrap();
    let total: u64 = plane
        .bytes()
        .chunks(usize::try_from(plane.stride()).unwrap())
        .take(rows)
        .flat_map(|row| &row[..width])
        .map(|sample| u64::from(*sample))
        .sum();
    total as f64 / (width * rows) as f64
}

/// An encoder's settings for the tests' pictures of `size`.
#[cfg(target_os = "linux")]
pub(crate) fn config(size: Size) -> EncoderConfig {
    EncoderConfig::new(size, FrameRate::new(30).unwrap(), Bitrate::new(4_000_000).unwrap())
}

/// The first `frames` pictures of the moving gradient, encoded on the processor.
#[cfg(target_os = "linux")]
pub(crate) fn software_stream(size: Size, frames: u32) -> Vec<EncodedFrame> {
    let mut encoder = SoftwareEncoder::open(&config(size)).unwrap();
    (0..frames)
        .map(|frame| {
            encoder
                .encode(&gradient(size, frame), Keyframe::AsNeeded)
                .unwrap()
                .unwrap()
        })
        .collect()
}

/// Whether each luma sample of `got` is within 8 of `wanted`'s.
#[cfg(target_os = "linux")]
pub(crate) fn assert_close(got: &Nv12Picture, wanted: &Nv12Picture) {
    assert_eq!(got.size(), wanted.size());
    let width = usize::try_from(got.size().width()).unwrap();
    let rows = |picture: &Nv12Picture| -> Vec<Vec<u8>> {
        picture
            .luma()
            .bytes()
            .chunks(usize::try_from(picture.luma().stride()).unwrap())
            .map(|row| row[..width].to_vec())
            .collect()
    };
    for (row, sent) in rows(got).iter().zip(rows(wanted)) {
        for (sample, source) in row.iter().zip(sent) {
            assert!(sample.abs_diff(source) <= 8, "luma {sample} for {source}");
        }
    }
}
