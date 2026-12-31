//! Pictures from `loaf-codecs` as GPUI reads their pixels.

#[cfg(target_os = "linux")]
use std::os::fd::BorrowedFd;

use alloc::sync::Arc;

use gpui::{VideoFrame, VideoFrameError, VideoRotation, VideoStream, YuvMatrix, YuvRange};
#[cfg(target_os = "linux")]
use loaf_codecs::GpuNv12Picture;
use loaf_codecs::{Colour, I420Picture, Matrix, Nv12Picture, Range};

#[cfg(target_os = "linux")]
use crate::ui::video::GpuBuffers;

/// `matrix` as GPUI names it.
#[must_use]
pub const fn yuv_matrix(matrix: Matrix) -> YuvMatrix {
    match matrix {
        Matrix::Bt601 => YuvMatrix::Bt601,
        Matrix::Bt709 => YuvMatrix::Bt709,
        Matrix::Bt2020 => YuvMatrix::Bt2020,
        Matrix::Smpte240m => YuvMatrix::Smpte240m,
    }
}

/// `colour` as GPUI names its two parts.
const fn yuv(colour: Colour) -> (YuvMatrix, YuvRange) {
    let range = match colour.range {
        Range::Limited => YuvRange::Limited,
        Range::Full => YuvRange::Full,
    };
    (yuv_matrix(colour.matrix), range)
}

/// An NV12 picture in memory, as GPUI reads its two planes.
pub struct Nv12Pixels(Nv12Picture);

impl Nv12Pixels {
    /// `picture` as the next frame of `stream`, turned by `rotation` and
    /// drawn in the picture's own colour, its pixels shared.
    ///
    /// # Errors
    ///
    /// Why GPUI refuses the picture's planes.
    pub fn frame_on(
        picture: Nv12Picture,
        stream: &VideoStream,
        rotation: VideoRotation,
    ) -> Result<Arc<VideoFrame>, VideoFrameError> {
        let (matrix, range) = yuv(picture.colour());
        stream.nv12_frame(Arc::new(Self(picture)), matrix, range, rotation)
    }
}

/// An I420 picture in memory, as GPUI reads its three planes.
pub struct I420Pixels(I420Picture);

impl I420Pixels {
    /// `picture` as the next frame of `stream`, turned by `rotation` and
    /// drawn in the picture's own colour, its pixels shared.
    ///
    /// # Errors
    ///
    /// Why GPUI refuses the picture's planes.
    pub fn frame_on(
        picture: I420Picture,
        stream: &VideoStream,
        rotation: VideoRotation,
    ) -> Result<Arc<VideoFrame>, VideoFrameError> {
        let (matrix, range) = yuv(picture.colour());
        stream.frame(Arc::new(Self(picture)), matrix, range, rotation)
    }
}

impl gpui::I420Planes for I420Pixels {
    fn width(&self) -> u32 {
        self.0.size().width()
    }

    fn height(&self) -> u32 {
        self.0.size().height()
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        let plane = match index {
            0 => self.0.luma(),
            1 => self.0.blue(),
            _ => self.0.red(),
        };
        (plane.bytes(), plane.stride())
    }
}

impl gpui::Nv12Planes for Nv12Pixels {
    fn width(&self) -> u32 {
        self.0.size().width()
    }

    fn height(&self) -> u32 {
        self.0.size().height()
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        let plane = if index == 0 { self.0.luma() } else { self.0.chroma() };
        (plane.bytes(), plane.stride())
    }
}

/// An NV12 picture in the GPU buffer it was decoded into, as GPUI imports
/// it. The buffer is the picture's until this is dropped.
#[cfg(target_os = "linux")]
pub struct GpuPixels {
    /// The picture.
    picture: GpuNv12Picture,
    /// Whether the feed the picture is shown on is drawn from GPU buffers.
    buffers: GpuBuffers,
}

#[cfg(target_os = "linux")]
impl GpuPixels {
    /// `picture` as the next frame of `stream`, turned by `rotation` and
    /// drawn in the picture's own colour from its GPU buffer, for a feed
    /// whose use of GPU buffers is `buffers`: a renderer that can't import
    /// the picture's buffer ends that use.
    ///
    /// # Errors
    ///
    /// Why GPUI refuses the picture's layout.
    pub(crate) fn frame_on(
        picture: GpuNv12Picture,
        buffers: GpuBuffers,
        stream: &VideoStream,
        rotation: VideoRotation,
    ) -> Result<Arc<VideoFrame>, VideoFrameError> {
        let (matrix, range) = yuv(picture.colour());
        stream.gpu_nv12_frame(Arc::new(Self { picture, buffers }), matrix, range, rotation)
    }
}

#[cfg(target_os = "linux")]
impl gpui::GpuNv12 for GpuPixels {
    fn width(&self) -> u32 {
        self.picture.size().width()
    }

    fn height(&self) -> u32 {
        self.picture.size().height()
    }

    fn fd(&self) -> BorrowedFd<'_> {
        self.picture.fd()
    }

    fn modifier(&self) -> u64 {
        self.picture.modifier()
    }

    fn plane(&self, index: usize) -> (u32, u32) {
        let [luma, chroma] = self.picture.planes();
        let plane = if index == 0 { luma } else { chroma };
        (plane.offset, plane.pitch)
    }

    fn mark_not_imported(&self) {
        self.buffers.mark_not_imported();
    }
}
