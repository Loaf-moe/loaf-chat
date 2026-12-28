//! Pictures, and the measures an encoder and a decoder are told.

use alloc::borrow::Cow;
use alloc::sync::Arc;
use core::fmt;
use core::num::NonZeroU32;

use crate::error::BackendError;

#[cfg(target_os = "linux")]
use crate::linux::gpu_picture::GpuNv12Picture;
#[cfg(target_os = "macos")]
use crate::macos::bridge::PixelBuffer;

/// A video codec Loaf receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// H.264, the one codec Loaf also sends.
    H264,
    /// VP8.
    Vp8,
    /// VP9.
    Vp9,
    /// AV1.
    Av1,
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::H264 => "H.264",
            Self::Vp8 => "VP8",
            Self::Vp9 => "VP9",
            Self::Av1 => "AV1",
        })
    }
}

/// A picture's size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Pixels across.
    width: NonZeroU32,
    /// Pixels down.
    height: NonZeroU32,
}

impl Size {
    /// `width` by `height`; `None` when either is zero.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Option<Self> {
        match (NonZeroU32::new(width), NonZeroU32::new(height)) {
            (Some(width), Some(height)) => Some(Self { width, height }),
            _ => None,
        }
    }

    /// Pixels across.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width.get()
    }

    /// Pixels down.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height.get()
    }

    /// The size of a plane holding one sample for every two by two
    /// pixels, rounded up.
    const fn halved(self) -> (u32, u32) {
        (self.width().div_ceil(2), self.height().div_ceil(2))
    }
}

/// Bits a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bitrate(NonZeroU32);

impl Bitrate {
    /// `bits` a second; `None` for zero.
    #[must_use]
    pub const fn new(bits: u32) -> Option<Self> {
        match NonZeroU32::new(bits) {
            Some(bits) => Some(Self(bits)),
            None => None,
        }
    }

    /// Bits a second.
    #[must_use]
    pub const fn bits_a_second(self) -> u32 {
        self.0.get()
    }

    /// Bits a second, as the type that is never zero.
    pub(crate) const fn as_non_zero(self) -> NonZeroU32 {
        self.0
    }
}

/// Frames a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRate(NonZeroU32);

impl FrameRate {
    /// `frames` a second; `None` for zero.
    #[must_use]
    pub const fn new(frames: u32) -> Option<Self> {
        match NonZeroU32::new(frames) {
            Some(frames) => Some(Self(frames)),
            None => None,
        }
    }

    /// Frames a second.
    #[must_use]
    pub const fn frames_a_second(self) -> u32 {
        self.0.get()
    }
}

/// When a frame is shown, in microseconds on its stream's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp(i64);

impl Timestamp {
    /// `micros` microseconds on the stream's clock.
    #[must_use]
    pub const fn from_micros(micros: i64) -> Self {
        Self(micros)
    }

    /// Microseconds on the stream's clock.
    #[must_use]
    pub const fn micros(self) -> i64 {
        self.0
    }
}

/// One plane of a picture: rows of samples, each row `stride` bytes apart.
#[derive(Clone)]
pub struct Plane {
    /// The rows, one after another, in whatever memory holds them.
    bytes: Arc<dyn AsRef<[u8]> + Send + Sync>,
    /// Bytes from one row's start to the next's.
    stride: u32,
}

impl fmt::Debug for Plane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plane")
            .field("bytes", &self.bytes().len())
            .field("stride", &self.stride)
            .finish()
    }
}

impl Plane {
    /// The rows in `bytes`, `stride` bytes apart.
    #[must_use]
    pub fn new(bytes: Arc<[u8]>, stride: u32) -> Self {
        Self::lent_by(bytes, stride)
    }

    /// The rows in the memory `owner` holds, `stride` bytes apart. The
    /// plane keeps `owner`, so a decoder's own picture is read where it
    /// is.
    #[must_use]
    pub fn lent_by(owner: impl AsRef<[u8]> + Send + Sync + 'static, stride: u32) -> Self {
        Self {
            bytes: Arc::new(owner),
            stride,
        }
    }

    /// The rows, one after another.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        (*self.bytes).as_ref()
    }

    /// Bytes from one row's start to the next's.
    #[must_use]
    pub const fn stride(&self) -> u32 {
        self.stride
    }

    /// Whether the plane holds `rows` rows of `row_bytes` bytes. The last
    /// row may end where its samples do.
    fn holds(&self, row_bytes: u32, rows: u32) -> bool {
        let Some(last_row) = rows.checked_sub(1) else {
            return true;
        };
        let needed = u64::from(self.stride)
            .saturating_mul(u64::from(last_row))
            .saturating_add(u64::from(row_bytes));
        self.stride >= row_bytes && u64::try_from(self.bytes().len()).is_ok_and(|held| held >= needed)
    }
}

/// A picture in memory as NV12: a plane of luma, and a plane of chroma
/// pairs, one pair for every two by two pixels.
#[derive(Debug, Clone)]
pub struct Nv12Picture {
    /// Its size.
    size: Size,
    /// One byte a pixel.
    luma: Plane,
    /// Two bytes for every two by two pixels.
    chroma: Plane,
}

impl Nv12Picture {
    /// The picture of `size` in `luma` and `chroma`; `None` when a plane
    /// is too short for the size.
    #[must_use]
    pub fn new(size: Size, luma: Plane, chroma: Plane) -> Option<Self> {
        let (pairs, rows) = size.halved();
        (luma.holds(size.width(), size.height()) && chroma.holds(pairs.checked_mul(2)?, rows)).then_some(Self {
            size,
            luma,
            chroma,
        })
    }

    /// Its size.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// One byte a pixel.
    #[must_use]
    pub const fn luma(&self) -> &Plane {
        &self.luma
    }

    /// Two bytes for every two by two pixels.
    #[must_use]
    pub const fn chroma(&self) -> &Plane {
        &self.chroma
    }
}

/// A picture in memory as I420: a plane of luma and two of chroma, each
/// chroma sample covering two by two pixels.
#[derive(Debug, Clone)]
pub struct I420Picture {
    /// Its size.
    size: Size,
    /// One byte a pixel.
    luma: Plane,
    /// The blue difference.
    blue: Plane,
    /// The red difference.
    red: Plane,
}

impl I420Picture {
    /// The picture of `size` in its three planes; `None` when a plane is
    /// too short for the size.
    #[must_use]
    pub fn new(size: Size, luma: Plane, blue: Plane, red: Plane) -> Option<Self> {
        let (samples, rows) = size.halved();
        (luma.holds(size.width(), size.height()) && blue.holds(samples, rows) && red.holds(samples, rows))
            .then_some(Self { size, luma, blue, red })
    }

    /// Its size.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// One byte a pixel.
    #[must_use]
    pub const fn luma(&self) -> &Plane {
        &self.luma
    }

    /// The blue difference.
    #[must_use]
    pub const fn blue(&self) -> &Plane {
        &self.blue
    }

    /// The red difference.
    #[must_use]
    pub const fn red(&self) -> &Plane {
        &self.red
    }
}

/// A picture a camera took, as an encoder takes it.
#[derive(Debug, Clone)]
pub enum CapturedPicture {
    /// NV12 in memory.
    Nv12(Nv12Picture),
    /// A pixel buffer, as a camera on macOS fills one.
    #[cfg(target_os = "macos")]
    PixelBuffer(PixelBuffer),
}

/// A decoded picture, as it can be drawn.
impl CapturedPicture {
    /// The picture in memory: itself, or a copy of the pixel buffer it is
    /// in.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unnecessary_wraps,
            reason = "only a pixel buffer's copy can fail, and only macOS has one"
        )
    )]
    pub(crate) fn in_memory(&self) -> Result<Cow<'_, Nv12Picture>, BackendError> {
        match self {
            Self::Nv12(picture) => Ok(Cow::Borrowed(picture)),
            #[cfg(target_os = "macos")]
            Self::PixelBuffer(buffer) => Ok(Cow::Owned(buffer.copied_to_memory()?)),
        }
    }
}

#[derive(Debug, Clone)]
pub enum DecodedPicture {
    /// I420 in memory, from a software decoder.
    I420(I420Picture),
    /// NV12 in memory.
    Nv12(Nv12Picture),
    /// A pixel buffer, from VideoToolbox.
    #[cfg(target_os = "macos")]
    PixelBuffer(PixelBuffer),
    /// NV12 in the GPU buffer a hardware decoder wrote it into on Linux.
    #[cfg(target_os = "linux")]
    Gpu(GpuNv12Picture),
}

#[cfg(test)]
pub(crate) mod unit_tests {
    use alloc::vec;

    use super::*;

    /// A 4 by 2 picture of mid grey.
    pub(crate) fn grey_nv12() -> CapturedPicture {
        let size = Size::new(4, 2).unwrap();
        let luma = Plane::new(vec![128; 8].into(), 4);
        let chroma = Plane::new(vec![128; 4].into(), 4);
        CapturedPicture::Nv12(Nv12Picture::new(size, luma, chroma).unwrap())
    }

    /// A 4 by 2 picture of mid grey.
    pub(crate) fn grey_i420() -> I420Picture {
        let size = Size::new(4, 2).unwrap();
        let luma = Plane::new(vec![128; 8].into(), 4);
        let chroma = || Plane::new(vec![128; 2].into(), 2);
        I420Picture::new(size, luma, chroma(), chroma()).unwrap()
    }

    #[test]
    fn a_size_has_no_empty_side() {
        assert!(Size::new(0, 720).is_none());
        assert!(Size::new(1280, 0).is_none());
    }

    #[test]
    fn a_picture_with_a_plane_too_short_for_its_size_is_not_made() {
        let size = Size::new(4, 2).unwrap();
        let luma = || Plane::new(vec![0; 8].into(), 4);

        assert!(Nv12Picture::new(size, luma(), Plane::new(vec![0; 3].into(), 4)).is_none());
        assert!(Nv12Picture::new(size, Plane::new(vec![0; 7].into(), 4), Plane::new(vec![0; 4].into(), 4)).is_none());
        assert!(
            I420Picture::new(
                size,
                luma(),
                Plane::new(vec![0; 2].into(), 2),
                Plane::new(vec![0; 1].into(), 2)
            )
            .is_none()
        );
    }

    #[test]
    fn a_picture_of_odd_size_has_chroma_rounded_up() {
        let size = Size::new(3, 3).unwrap();
        let luma = Plane::new(vec![0; 9].into(), 3);

        // Two rows of two pairs.
        assert!(Nv12Picture::new(size, luma.clone(), Plane::new(vec![0; 8].into(), 4)).is_some());
        assert!(Nv12Picture::new(size, luma, Plane::new(vec![0; 4].into(), 4)).is_none());
    }

    #[test]
    fn a_plane_may_have_rows_wider_than_the_picture() {
        let size = Size::new(4, 2).unwrap();
        // Rows of 6 bytes; the last row needs only the picture's 4.
        let luma = Plane::new(vec![0; 10].into(), 6);

        assert!(Nv12Picture::new(size, luma, Plane::new(vec![0; 4].into(), 6)).is_some());
    }
}
