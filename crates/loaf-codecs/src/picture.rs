//! Pictures, and the measures an encoder and a decoder are told.

use alloc::borrow::Cow;
use alloc::sync::Arc;
use core::fmt;
use core::num::NonZeroU32;

use crate::colour::Colour;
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
    pub(crate) const fn halved(self) -> (u32, u32) {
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

    /// A copy of `rows` rows of `row_bytes` samples out of `lent`, where
    /// they lie `stride` bytes apart: in the copy they lie one after
    /// another. `None` when `lent` is too short for them. The last row
    /// lent may end where its samples do.
    #[must_use]
    pub fn of_rows_in(lent: &[u8], stride: usize, row_bytes: u32, rows: u32) -> Option<Self> {
        let row = usize::try_from(row_bytes).ok()?;
        let count = usize::try_from(rows).ok()?;
        let mut copy = Vec::with_capacity(row.checked_mul(count)?);
        for from in lent.chunks(stride.max(1)).take(count) {
            copy.extend_from_slice(from.get(..row)?);
        }
        (stride >= row && copy.len() == row.checked_mul(count)?).then(|| Self::lent_by(copy, row_bytes))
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

    /// Whether the plane holds `rows` whole rows, each of at least
    /// `row_bytes` bytes: what reads a plane reads every row to its
    /// stride.
    fn holds(&self, row_bytes: u32, rows: u32) -> bool {
        let needed = u64::from(self.stride).saturating_mul(u64::from(rows));
        self.stride >= row_bytes && u64::try_from(self.bytes().len()).is_ok_and(|held| held >= needed)
    }
}

/// A picture in memory as NV12: a plane of luma, and a plane of chroma
/// pairs, one pair for every two by two pixels.
#[derive(Debug, Clone)]
pub struct Nv12Picture {
    /// Its size.
    size: Size,
    /// How its samples stand for colours.
    colour: Colour,
    /// One byte a pixel.
    luma: Plane,
    /// Two bytes for every two by two pixels.
    chroma: Plane,
    /// The rows of both planes in one piece of memory, for a picture
    /// made packed.
    packed: Option<Rows>,
}

/// Some of the bytes of a piece of memory that is shared.
#[derive(Debug, Clone)]
struct Rows {
    /// The memory.
    #[expect(
        clippy::rc_buffer,
        reason = "the Vec is the memory handed over, which an Arc<[u8]> would copy"
    )]
    bytes: Arc<Vec<u8>>,
    /// Where the rows start.
    from: usize,
    /// Where they end.
    to: usize,
}

impl AsRef<[u8]> for Rows {
    fn as_ref(&self) -> &[u8] {
        self.bytes.get(self.from..self.to).unwrap_or(&[])
    }
}

impl Nv12Picture {
    /// The picture of `size` in `luma` and `chroma`, whose samples stand
    /// for colours as `colour` says; `None` when a plane is too short for
    /// the size.
    #[must_use]
    pub fn new(size: Size, colour: Colour, luma: Plane, chroma: Plane) -> Option<Self> {
        let (pairs, rows) = size.halved();
        (luma.holds(size.width(), size.height()) && chroma.holds(pairs.checked_mul(2)?, rows)).then_some(Self {
            size,
            colour,
            luma,
            chroma,
            packed: None,
        })
    }

    /// The picture of `size` whose rows `bytes` holds packed together:
    /// every luma row, each as wide as the picture, then every chroma
    /// row, each a whole number of pairs; its samples stand for colours
    /// as `colour` says. `None` when `bytes` is too short for those rows.
    /// The picture keeps `bytes` and copies nothing.
    #[must_use]
    pub fn from_packed(bytes: Vec<u8>, size: Size, colour: Colour) -> Option<Self> {
        let (pairs, rows) = size.halved();
        let chroma_stride = pairs.checked_mul(2)?;
        let luma_bytes = usize::try_from(u64::from(size.width()).checked_mul(u64::from(size.height()))?).ok()?;
        let chroma_bytes = usize::try_from(u64::from(chroma_stride).checked_mul(u64::from(rows))?).ok()?;
        let end = luma_bytes.checked_add(chroma_bytes)?;
        let bytes = Arc::new(bytes);
        let rows_in = |from, to| Rows {
            bytes: Arc::clone(&bytes),
            from,
            to,
        };
        (bytes.len() >= end).then(|| Self {
            size,
            colour,
            luma: Plane::lent_by(rows_in(0, luma_bytes), size.width()),
            chroma: Plane::lent_by(rows_in(luma_bytes, end), chroma_stride),
            packed: Some(rows_in(0, end)),
        })
    }

    /// The picture's rows packed together, for a picture that was made
    /// so: what a GPU's encoder takes from memory.
    #[must_use]
    pub fn packed(&self) -> Option<&[u8]> {
        self.packed.as_ref().map(AsRef::as_ref)
    }

    /// Its size.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// How its samples stand for colours.
    #[must_use]
    pub const fn colour(&self) -> Colour {
        self.colour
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
    /// How its samples stand for colours.
    colour: Colour,
    /// One byte a pixel.
    luma: Plane,
    /// The blue difference.
    blue: Plane,
    /// The red difference.
    red: Plane,
}

impl I420Picture {
    /// The picture of `size` in its three planes, whose samples stand for
    /// colours as `colour` says; `None` when a plane is too short for the
    /// size.
    #[must_use]
    pub fn new(size: Size, colour: Colour, luma: Plane, blue: Plane, red: Plane) -> Option<Self> {
        let (samples, rows) = size.halved();
        (luma.holds(size.width(), size.height()) && blue.holds(samples, rows) && red.holds(samples, rows)).then_some(
            Self {
                size,
                colour,
                luma,
                blue,
                red,
            },
        )
    }

    /// Its size.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// How its samples stand for colours.
    #[must_use]
    pub const fn colour(&self) -> Colour {
        self.colour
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

/// A picture a camera or a screen capture took, as an encoder takes it.
#[derive(Debug, Clone)]
pub enum CapturedPicture {
    /// NV12 in memory.
    Nv12(Nv12Picture),
    /// NV12 in a GPU buffer on Linux, as [`GpuConverter`](crate::GpuConverter)
    /// makes one.
    #[cfg(target_os = "linux")]
    GpuNv12(GpuNv12Picture),
    /// A pixel buffer, as a camera on macOS fills one.
    #[cfg(target_os = "macos")]
    PixelBuffer(PixelBuffer),
}

impl CapturedPicture {
    /// The picture's size; `None` for a pixel buffer with an empty side.
    #[must_use]
    pub fn size(&self) -> Option<Size> {
        match self {
            Self::Nv12(picture) => Some(picture.size()),
            #[cfg(target_os = "linux")]
            Self::GpuNv12(picture) => Some(picture.size()),
            #[cfg(target_os = "macos")]
            Self::PixelBuffer(buffer) => buffer.size(),
        }
    }

    /// How the picture's samples stand for colours.
    #[must_use]
    pub fn colour(&self) -> Colour {
        match self {
            Self::Nv12(picture) => picture.colour(),
            #[cfg(target_os = "linux")]
            Self::GpuNv12(picture) => picture.colour(),
            #[cfg(target_os = "macos")]
            Self::PixelBuffer(buffer) => buffer.colour(),
        }
    }

    /// The picture in memory: itself, or a copy of the pixel buffer or GPU
    /// buffer it is in.
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux")),
        expect(
            clippy::unnecessary_wraps,
            reason = "only a copy out of a buffer can fail, and only macOS and Linux have one"
        )
    )]
    pub(crate) fn in_memory(&self) -> Result<Cow<'_, Nv12Picture>, BackendError> {
        match self {
            Self::Nv12(picture) => Ok(Cow::Borrowed(picture)),
            #[cfg(target_os = "linux")]
            Self::GpuNv12(picture) => Ok(Cow::Owned(picture.downloaded()?)),
            #[cfg(target_os = "macos")]
            Self::PixelBuffer(buffer) => Ok(Cow::Owned(buffer.copied_to_memory()?)),
        }
    }
}

/// A decoded picture, as it can be drawn.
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

impl DecodedPicture {
    /// How the picture's samples stand for colours.
    #[must_use]
    pub fn colour(&self) -> Colour {
        match self {
            Self::I420(picture) => picture.colour(),
            Self::Nv12(picture) => picture.colour(),
            #[cfg(target_os = "macos")]
            Self::PixelBuffer(buffer) => buffer.colour(),
            #[cfg(target_os = "linux")]
            Self::Gpu(picture) => picture.colour(),
        }
    }
}

#[cfg(test)]
pub(crate) mod unit_tests {
    use alloc::vec;

    use super::*;
    use crate::colour::{Matrix, Range};

    /// The colour the tests' pictures are said to have.
    pub(crate) const BT709: Colour = Colour::new(Matrix::Bt709, Range::Limited);

    /// A 4 by 2 picture of mid grey.
    pub(crate) fn grey_nv12() -> CapturedPicture {
        let size = Size::new(4, 2).unwrap();
        let luma = Plane::new(vec![128; 8].into(), 4);
        let chroma = Plane::new(vec![128; 4].into(), 4);
        CapturedPicture::Nv12(Nv12Picture::new(size, BT709, luma, chroma).unwrap())
    }

    /// A 4 by 2 picture of mid grey.
    pub(crate) fn grey_i420() -> I420Picture {
        let size = Size::new(4, 2).unwrap();
        let luma = Plane::new(vec![128; 8].into(), 4);
        let chroma = || Plane::new(vec![128; 2].into(), 2);
        I420Picture::new(size, BT709, luma, chroma(), chroma()).unwrap()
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

        assert!(Nv12Picture::new(size, BT709, luma(), Plane::new(vec![0; 3].into(), 4)).is_none());
        assert!(
            Nv12Picture::new(
                size,
                BT709,
                Plane::new(vec![0; 7].into(), 4),
                Plane::new(vec![0; 4].into(), 4)
            )
            .is_none()
        );
        assert!(
            I420Picture::new(
                size,
                BT709,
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
        assert!(Nv12Picture::new(size, BT709, luma.clone(), Plane::new(vec![0; 8].into(), 4)).is_some());
        assert!(Nv12Picture::new(size, BT709, luma, Plane::new(vec![0; 4].into(), 4)).is_none());
    }

    #[test]
    fn a_plane_may_have_rows_wider_than_the_picture() {
        let size = Size::new(4, 2).unwrap();
        let luma = Plane::new(vec![0; 12].into(), 6);

        assert!(Nv12Picture::new(size, BT709, luma, Plane::new(vec![0; 6].into(), 6)).is_some());
    }

    #[test]
    fn a_packed_picture_is_read_as_planes_and_whole() {
        // 3 by 3: three luma rows of 3, then two chroma rows of 4.
        let bytes: Vec<u8> = (1..=17).collect();

        let picture = Nv12Picture::from_packed(bytes.clone(), Size::new(3, 3).unwrap(), BT709).unwrap();

        assert_eq!((picture.luma().bytes(), picture.luma().stride()), (&bytes[..9], 3));
        assert_eq!((picture.chroma().bytes(), picture.chroma().stride()), (&bytes[9..], 4));
        assert_eq!(picture.packed(), Some(bytes.as_slice()));
    }

    #[test]
    fn packed_bytes_too_few_for_the_size_are_no_picture() {
        assert!(Nv12Picture::from_packed(vec![0; 11], Size::new(4, 2).unwrap(), BT709).is_none());
    }

    #[test]
    fn bytes_after_a_packed_picture_are_left_out() {
        let picture = Nv12Picture::from_packed(vec![0; 16], Size::new(4, 2).unwrap(), BT709).unwrap();

        assert_eq!(picture.chroma().bytes().len(), 4);
        assert_eq!(picture.packed().map(<[u8]>::len), Some(12));
    }

    #[test]
    fn a_picture_made_of_two_planes_isnt_packed() {
        let size = Size::new(4, 2).unwrap();
        let picture = Nv12Picture::new(
            size,
            BT709,
            Plane::new(vec![0; 8].into(), 4),
            Plane::new(vec![0; 4].into(), 4),
        );

        assert_eq!(picture.unwrap().packed(), None);
    }

    #[test]
    fn a_plane_whose_last_row_ends_before_its_stride_is_refused() {
        let size = Size::new(4, 2).unwrap();
        // Rows of 6 bytes, the last cut where the picture's 4 end: a
        // renderer reads whole rows.
        let luma = Plane::new(vec![0; 10].into(), 6);

        assert!(Nv12Picture::new(size, BT709, luma, Plane::new(vec![0; 6].into(), 6)).is_none());
    }

    #[test]
    fn rows_copied_out_of_wider_ones_lie_one_after_another() {
        // Two rows of 3 samples, 5 bytes apart, the last cut short.
        let lent = [1, 2, 3, 0, 0, 4, 5, 6];

        let plane = Plane::of_rows_in(&lent, 5, 3, 2).unwrap();

        assert_eq!((plane.bytes(), plane.stride()), (&[1, 2, 3, 4, 5, 6][..], 3));
        assert!(Plane::of_rows_in(&lent, 5, 3, 3).is_none(), "a third row isn't there");
    }
}
