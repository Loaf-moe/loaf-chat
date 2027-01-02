//! Decoded video frames for [`surface`](crate::surface). Loaf's addition to
//! GPUI: the wgpu and Metal renderers draw them.
//!
//! A frame is 8-bit YUV 4:2:0 in one of the layouts decoders and cameras hand
//! out: three planes (I420), two planes with the chroma interleaved (NV12),
//! or on Linux an NV12 picture in a GPU buffer. The renderer uploads planes
//! in memory as they are, imports a GPU buffer without copying it, and
//! converts to RGB in the fragment shader, so no frame is colour-converted or
//! repacked on the CPU.

use crate::{DevicePixels, Size, size};
use std::fmt;
#[cfg(target_os = "linux")]
use std::os::fd::BorrowedFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Pixels of one I420 frame. Implemented by whatever owns the decoded buffer,
/// so a decoder's own allocation can be shown without copying it first.
pub trait I420Planes: Send + Sync + 'static {
    /// Width of the luma plane in pixels.
    fn width(&self) -> u32;
    /// Height of the luma plane in pixels.
    fn height(&self) -> u32;
    /// Plane `0` (Y), `1` (U) or `2` (V): its bytes and the distance in bytes
    /// between the starts of consecutive rows.
    fn plane(&self, index: usize) -> (&[u8], u32);
}

/// Pixels of one NV12 frame. Implemented by whatever owns the buffer, so a
/// camera's or decoder's own allocation can be shown without copying it first.
pub trait Nv12Planes: Send + Sync + 'static {
    /// Width of the luma plane in pixels.
    fn width(&self) -> u32;
    /// Height of the luma plane in pixels.
    fn height(&self) -> u32;
    /// Plane `0` (Y) or `1` (Cb and Cr, interleaved): its bytes and the
    /// distance in bytes between the starts of consecutive rows.
    fn plane(&self, index: usize) -> (&[u8], u32);
}

/// One NV12 picture in a GPU buffer (a DMA-BUF), as a hardware decoder
/// exports it. Implemented by whatever keeps the buffer's contents: the
/// renderer holds the picture until it has stopped drawing it, and nothing
/// may write the buffer until then.
#[cfg(target_os = "linux")]
pub trait GpuNv12: Send + Sync + 'static {
    /// Width of the luma plane in pixels.
    fn width(&self) -> u32;
    /// Height of the luma plane in pixels.
    fn height(&self) -> u32;
    /// The buffer holding both planes.
    fn fd(&self) -> BorrowedFd<'_>;
    /// How the buffer's memory is laid out, as DRM names it.
    fn modifier(&self) -> u64;
    /// Plane `0` (Y) or `1` (Cb and Cr, interleaved): how many bytes into
    /// the buffer it starts, and the distance in bytes between the starts
    /// of consecutive rows.
    fn plane(&self, index: usize) -> (u32, u32);
    /// Tells whoever made the picture that the renderer couldn't import
    /// its buffer and draws nothing of it, so the pictures that follow can
    /// come from memory. Called on the thread that renders.
    fn mark_not_imported(&self);
}

/// Where a frame's pixels are, and how they are laid out.
#[derive(Clone)]
pub enum VideoPixels {
    /// Three planes in memory: Y, U and V.
    I420(Arc<dyn I420Planes>),
    /// Two planes in memory: Y, then Cb and Cr interleaved.
    Nv12(Arc<dyn Nv12Planes>),
    /// Two planes in a GPU buffer, which only a renderer that imports GPU
    /// buffers draws ([`GpuSpecs::imports_gpu_buffers`](crate::GpuSpecs)).
    #[cfg(target_os = "linux")]
    Gpu(Arc<dyn GpuNv12>),
}

impl VideoPixels {
    /// Width and height of the luma plane in pixels.
    fn size(&self) -> (u32, u32) {
        match self {
            Self::I420(planes) => (planes.width(), planes.height()),
            Self::Nv12(planes) => (planes.width(), planes.height()),
            #[cfg(target_os = "linux")]
            Self::Gpu(picture) => (picture.width(), picture.height()),
        }
    }
}

/// Which YUV→RGB matrix a frame was encoded with. There is no default:
/// what makes a frame says which.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum YuvMatrix {
    /// ITU-R BT.601, standard definition.
    Bt601,
    /// ITU-R BT.709, high definition.
    Bt709,
    /// ITU-R BT.2020 with non-constant luminance.
    Bt2020,
    /// SMPTE 240M.
    Smpte240m,
}

/// Whether a frame uses the full 0–255 range or video range (16–235 luma,
/// 16–240 chroma). There is no default: what makes a frame says which.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum YuvRange {
    /// Video range.
    Limited,
    /// Full range.
    Full,
}

/// The clockwise turn that shows a frame upright. A phone held sideways
/// sends its camera's pixels as they are and says how far to turn them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoRotation {
    /// The pixels are upright.
    #[default]
    None,
    /// A quarter turn clockwise: the pixels' left edge is the picture's top.
    Quarter,
    /// A half turn.
    Half,
    /// Three quarter turns clockwise: the pixels' right edge is the picture's top.
    ThreeQuarters,
}

impl VideoRotation {
    /// The size of a picture of `size` pixels once turned upright: one on
    /// its side is as wide as its pixels are tall.
    pub fn upright(self, size: Size<DevicePixels>) -> Size<DevicePixels> {
        match self {
            Self::None | Self::Half => size,
            Self::Quarter | Self::ThreeQuarters => crate::size(size.height, size.width),
        }
    }

    /// The rows `(a, b, c, 0)` that take a point `(u, v)` of the upright
    /// picture, each from 0 to 1, to the frame's texture coordinates as
    /// `a * u + b * v + c`. `mirrored` flips the upright picture left to right.
    pub fn texture_rows(self, mirrored: bool) -> [[f32; 4]; 2] {
        // `u` after the flip, and one minus it.
        let (across, back) = if mirrored {
            ([-1.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0])
        } else {
            ([1.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 1.0, 0.0])
        };
        let down = [0.0, 1.0, 0.0, 0.0];
        let up = [0.0, -1.0, 1.0, 0.0];
        match self {
            Self::None => [across, down],
            Self::Quarter => [down, back],
            Self::Half => [back, up],
            Self::ThreeQuarters => [up, across],
        }
    }
}

/// Why a buffer can't be a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoFrameError {
    /// Width or height is zero.
    BadDimensions {
        /// The width given.
        width: u32,
        /// The height given.
        height: u32,
    },
    /// A plane's stride is narrower than its row, or its data shorter than
    /// `stride * rows`.
    BadPlane {
        /// The plane, counted from `0` (Y).
        index: usize,
    },
}

impl fmt::Display for VideoFrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadDimensions { width, height } => {
                write!(f, "unsupported frame size {width}x{height}")
            }
            Self::BadPlane { index } => write!(f, "plane {index} is too small for its frame"),
        }
    }
}

impl std::error::Error for VideoFrameError {}

/// Identifies one stream of frames, such as one participant's camera. The
/// renderer keeps one set of textures per stream and reuses them frame to
/// frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoStreamId(u64);

impl VideoStreamId {
    /// The raw id, for renderers.
    pub fn as_u64(self) -> u64 {
        self.0
    }
}

/// The producer side of a stream. Cheap to share between threads: a decoder
/// thread calls [`VideoStream::frame`] and hands the result to the UI.
///
/// A renderer keeps the textures of one frame per stream, so a scene draws
/// one frame of a stream, in as many surfaces as it likes.
#[derive(Debug)]
pub struct VideoStream {
    id: VideoStreamId,
    generation: AtomicU64,
}

impl Default for VideoStream {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoStream {
    /// A stream with an id no other stream in this process has.
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: VideoStreamId(NEXT.fetch_add(1, Ordering::Relaxed)),
            generation: AtomicU64::new(0),
        }
    }

    /// This stream's id.
    pub fn id(&self) -> VideoStreamId {
        self.id
    }

    /// The next frame of this stream, after checking its planes are large
    /// enough that the renderer can read them without going out of bounds.
    pub fn frame(
        &self,
        planes: Arc<dyn I420Planes>,
        matrix: YuvMatrix,
        range: YuvRange,
        rotation: VideoRotation,
    ) -> Result<Arc<VideoFrame>, VideoFrameError> {
        let chroma = (planes.width().div_ceil(2), planes.height().div_ceil(2));
        validate(
            (planes.width(), planes.height()),
            [chroma, chroma].into_iter(),
            |index| {
                let (data, stride) = planes.plane(index);
                (data.len() as u64, stride)
            },
        )?;
        Ok(self.next(VideoPixels::I420(planes), matrix, range, rotation))
    }

    /// The next frame of this stream from NV12 planes, after checking they
    /// are large enough that the renderer can read them without going out of
    /// bounds.
    pub fn nv12_frame(
        &self,
        planes: Arc<dyn Nv12Planes>,
        matrix: YuvMatrix,
        range: YuvRange,
        rotation: VideoRotation,
    ) -> Result<Arc<VideoFrame>, VideoFrameError> {
        validate(
            (planes.width(), planes.height()),
            [nv12_chroma(planes.width(), planes.height())].into_iter(),
            |index| {
                let (data, stride) = planes.plane(index);
                (data.len() as u64, stride)
            },
        )?;
        Ok(self.next(VideoPixels::Nv12(planes), matrix, range, rotation))
    }

    /// The next frame of this stream from an NV12 picture in a GPU buffer,
    /// after checking each plane's rows are as wide as the picture. The
    /// buffer's length is the importing driver's to check.
    #[cfg(target_os = "linux")]
    pub fn gpu_nv12_frame(
        &self,
        picture: Arc<dyn GpuNv12>,
        matrix: YuvMatrix,
        range: YuvRange,
        rotation: VideoRotation,
    ) -> Result<Arc<VideoFrame>, VideoFrameError> {
        validate(
            (picture.width(), picture.height()),
            [nv12_chroma(picture.width(), picture.height())].into_iter(),
            |index| (u64::MAX, picture.plane(index).1),
        )?;
        Ok(self.next(VideoPixels::Gpu(picture), matrix, range, rotation))
    }

    fn next(
        &self,
        pixels: VideoPixels,
        matrix: YuvMatrix,
        range: YuvRange,
        rotation: VideoRotation,
    ) -> Arc<VideoFrame> {
        Arc::new(VideoFrame {
            stream: self.id,
            generation: self.generation.fetch_add(1, Ordering::Relaxed) + 1,
            matrix,
            range,
            rotation,
            pixels,
        })
    }
}

/// The bytes in a row of an NV12 picture's chroma plane, and its rows.
fn nv12_chroma(width: u32, height: u32) -> (u32, u32) {
    (width.div_ceil(2).saturating_mul(2), height.div_ceil(2))
}

/// Checks a frame of `luma` width and height whose planes after the first
/// are `chroma` (each the bytes in a row, and the rows): `plane` gives a
/// plane's length in bytes and its stride.
fn validate(
    luma: (u32, u32),
    chroma: impl Iterator<Item = (u32, u32)>,
    plane: impl Fn(usize) -> (u64, u32),
) -> Result<(), VideoFrameError> {
    let (width, height) = luma;
    if width == 0 || height == 0 {
        return Err(VideoFrameError::BadDimensions { width, height });
    }
    for (index, (row, rows)) in std::iter::once(luma).chain(chroma).enumerate() {
        let (len, stride) = plane(index);
        let needed = u64::from(stride) * u64::from(rows);
        if stride < row || len < needed {
            return Err(VideoFrameError::BadPlane { index });
        }
    }
    Ok(())
}

/// One validated frame of a [`VideoStream`].
pub struct VideoFrame {
    stream: VideoStreamId,
    generation: u64,
    matrix: YuvMatrix,
    range: YuvRange,
    rotation: VideoRotation,
    pixels: VideoPixels,
}

impl VideoFrame {
    /// The stream this frame belongs to.
    pub fn stream(&self) -> VideoStreamId {
        self.stream
    }

    /// Increases by one with each frame of the stream; a renderer that already
    /// uploaded this generation can skip the upload.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Luma width in pixels.
    pub fn width(&self) -> u32 {
        self.pixels.size().0
    }

    /// Luma height in pixels.
    pub fn height(&self) -> u32 {
        self.pixels.size().1
    }

    /// The encoding matrix.
    pub fn matrix(&self) -> YuvMatrix {
        self.matrix
    }

    /// The encoding range.
    pub fn range(&self) -> YuvRange {
        self.range
    }

    /// The frame's pixels, already checked against the frame size.
    pub fn pixels(&self) -> &VideoPixels {
        &self.pixels
    }

    /// The turn that shows this frame upright.
    pub fn rotation(&self) -> VideoRotation {
        self.rotation
    }

    /// The size of the picture once turned upright: a frame on its side is
    /// as wide as its luma plane is tall.
    pub fn display_size(&self) -> Size<DevicePixels> {
        self.rotation.upright(size(
            DevicePixels(self.width() as i32),
            DevicePixels(self.height() as i32),
        ))
    }

    /// [`rgb_from_yuv`] for this frame's matrix and range.
    pub fn rgb_from_yuv(&self) -> [[f32; 4]; 3] {
        rgb_from_yuv(self.matrix, self.range)
    }
}

impl PartialEq for VideoFrame {
    fn eq(&self, other: &Self) -> bool {
        self.stream == other.stream && self.generation == other.generation
    }
}

impl Eq for VideoFrame {}

impl fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoFrame")
            .field("stream", &self.stream)
            .field("generation", &self.generation)
            .field("size", &(self.width(), self.height()))
            .field("matrix", &self.matrix)
            .field("range", &self.range)
            .field("rotation", &self.rotation)
            .finish()
    }
}

/// The rows of the 3×4 matrix that takes a normalized `(y, u, v, 1)` to
/// gamma-encoded RGB, with `range` and `matrix` folded in.
pub fn rgb_from_yuv(matrix: YuvMatrix, range: YuvRange) -> [[f32; 4]; 3] {
    let (kr, kb) = match matrix {
        YuvMatrix::Bt601 => (0.299_f32, 0.114_f32),
        YuvMatrix::Bt709 => (0.2126, 0.0722),
        YuvMatrix::Bt2020 => (0.2627, 0.0593),
        YuvMatrix::Smpte240m => (0.212, 0.087),
    };
    let kg = 1.0 - kr - kb;
    let (y_scale, y_offset, c_scale) = match range {
        YuvRange::Limited => (255.0 / 219.0, 16.0 / 255.0, 255.0 / 224.0),
        YuvRange::Full => (1.0, 0.0, 1.0),
    };
    let c_offset = 128.0 / 255.0;

    // RGB from Y' and centred Cb, Cr.
    let r_cr = 2.0 * (1.0 - kr);
    let g_cb = -2.0 * kb * (1.0 - kb) / kg;
    let g_cr = -2.0 * kr * (1.0 - kr) / kg;
    let b_cb = 2.0 * (1.0 - kb);

    // Fold the range scaling and offsets into each row.
    let row = |cb: f32, cr: f32| {
        [
            y_scale,
            cb * c_scale,
            cr * c_scale,
            -y_scale * y_offset - (cb + cr) * c_scale * c_offset,
        ]
    };
    [row(0.0, r_cr), row(g_cb, g_cr), row(b_cb, 0.0)]
}
