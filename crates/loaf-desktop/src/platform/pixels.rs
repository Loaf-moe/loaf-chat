//! Pictures from `loaf-codecs` as GPUI reads their pixels.

#[cfg(target_os = "linux")]
use std::os::fd::BorrowedFd;

#[cfg(target_os = "linux")]
use loaf_codecs::GpuNv12Picture;
use loaf_codecs::Nv12Picture;

#[cfg(target_os = "linux")]
use crate::ui::video::GpuBuffers;

/// An NV12 picture in memory, as GPUI reads its two planes.
pub struct Nv12Pixels(Nv12Picture);

impl From<Nv12Picture> for Nv12Pixels {
    fn from(picture: Nv12Picture) -> Self {
        Self(picture)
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
    /// `picture`, for a feed whose use of GPU buffers is `buffers`: a
    /// renderer that can't import the picture's buffer ends that use.
    pub(crate) fn new(picture: GpuNv12Picture, buffers: GpuBuffers) -> Self {
        Self { picture, buffers }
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
