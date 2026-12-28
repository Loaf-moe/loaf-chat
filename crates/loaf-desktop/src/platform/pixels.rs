//! Pictures from `loaf-codecs` as GPUI reads their pixels.

#[cfg(target_os = "linux")]
use std::os::fd::BorrowedFd;

#[cfg(target_os = "linux")]
use loaf_codecs::GpuNv12Picture;
use loaf_codecs::Nv12Picture;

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
pub struct GpuPixels(GpuNv12Picture);

#[cfg(target_os = "linux")]
impl From<GpuNv12Picture> for GpuPixels {
    fn from(picture: GpuNv12Picture) -> Self {
        Self(picture)
    }
}

#[cfg(target_os = "linux")]
impl gpui::GpuNv12 for GpuPixels {
    fn width(&self) -> u32 {
        self.0.size().width()
    }

    fn height(&self) -> u32 {
        self.0.size().height()
    }

    fn fd(&self) -> BorrowedFd<'_> {
        self.0.fd()
    }

    fn modifier(&self) -> u64 {
        self.0.modifier()
    }

    fn plane(&self, index: usize) -> (u32, u32) {
        let [luma, chroma] = self.0.planes();
        let plane = if index == 0 { luma } else { chroma };
        (plane.offset, plane.pitch)
    }
}
