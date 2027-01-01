//! A decoded picture that stays in the GPU buffer the decoder wrote it
//! into.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};

use kodecs_vaapi::decode::ExportedFrame;
use kodecs_vaapi::dmabuf::{DmaBuf, Plane};
use libva::DrmPrimeSurfaceDescriptor;

use crate::backend::BackendName;
use crate::error::{BackendError, BackendFailure, DecoderError};
use crate::linux::vaapi_cros;
use crate::picture::{Nv12Picture, Size};

/// Where one plane of a picture lies in its buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuPlane {
    /// How many bytes into the buffer the plane starts.
    pub offset: u32,
    /// How many bytes lie between one row's start and the next's.
    pub pitch: u32,
}

/// An NV12 picture in one GPU buffer, which a renderer imports and draws
/// without a copy. The buffer is the picture's for as long as any clone of
/// it lives: the decoder writes no later picture into it.
#[derive(Clone)]
pub struct GpuNv12Picture {
    /// The buffer, and what keeps the decoder from writing into it again.
    buffer: Arc<Buffer>,
    /// The picture's own handle on the buffer.
    fd: Arc<OwnedFd>,
    /// The picture's size.
    size: Size,
    /// How the buffer's memory is laid out, as DRM names it.
    modifier: u64,
    /// The luma plane, then the chroma plane.
    planes: [GpuPlane; 2],
}

/// What keeps a picture's buffer the picture's.
enum Buffer {
    /// The H.264 decoder's export of a surface, which holds the surface.
    Exported(ExportedFrame),
    /// Nothing more than the handle: the surface was made for this one
    /// picture, at a size the picture's lies within.
    OfOnePicture {
        /// The size the surface was made at.
        coded: Size,
    },
}

impl fmt::Debug for GpuNv12Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuNv12Picture")
            .field("size", &self.size)
            .field("modifier", &self.modifier)
            .field("planes", &self.planes)
            .finish_non_exhaustive()
    }
}

/// The planes of a surface's export: for each, the buffer it is in and
/// where it lies there. `layers` gives each layer's plane count, then its
/// planes' buffers, offsets and pitches.
fn planes_of(layers: impl Iterator<Item = (u32, [u8; 4], [u32; 4], [u32; 4])>) -> Vec<(u8, GpuPlane)> {
    layers
        .flat_map(|(count, buffers, offsets, pitches)| {
            buffers
                .into_iter()
                .zip(offsets.into_iter().zip(pitches))
                .take(usize::try_from(count).unwrap_or(usize::MAX))
                .map(|(buffer, (offset, pitch))| (buffer, GpuPlane { offset, pitch }))
        })
        .collect()
}

/// The luma and chroma planes among `planes`, when the picture is `buffers`
/// buffers and that is one buffer holding exactly those two.
fn luma_and_chroma(buffers: usize, planes: &[(u8, GpuPlane)]) -> Result<[GpuPlane; 2], BackendError> {
    match (buffers, planes) {
        (1, [(0, luma), (0, chroma)]) => Ok([*luma, *chroma]),
        _ => Err(BackendError::GpuLayout {
            buffers,
            planes: planes.len(),
        }),
    }
}

impl GpuNv12Picture {
    /// The picture `frame` exports, when it is one buffer holding a luma
    /// and a chroma plane.
    pub(crate) fn from_exported(frame: ExportedFrame) -> Result<Self, BackendError> {
        let planes = planes_of(
            frame
                .layers()
                .iter()
                .map(|layer| (layer.num_planes, layer.object_index, layer.offset, layer.pitch)),
        );
        let planes = luma_and_chroma(frame.objects().len(), &planes)?;
        let (Some(object), Some(size)) = (frame.objects().next(), Size::new(frame.width, frame.height)) else {
            return Err(BackendError::NotEightBit420);
        };
        Ok(Self {
            size,
            modifier: object.modifier,
            planes,
            fd: Arc::new(object.fd.try_clone_to_owned()?),
            buffer: Arc::new(Buffer::Exported(frame)),
        })
    }

    /// The picture of `size` in the surface `exported` describes, which was
    /// made at `coded` for this picture alone. The picture keeps its own
    /// handle on the buffer.
    pub(crate) fn from_surface_export(
        exported: &DrmPrimeSurfaceDescriptor,
        size: Size,
        coded: Size,
    ) -> Result<Self, BackendError> {
        let planes = planes_of(
            exported
                .layers
                .iter()
                .map(|layer| (layer.num_planes, layer.object_index, layer.offset, layer.pitch)),
        );
        let planes = luma_and_chroma(exported.objects.len(), &planes)?;
        let object = exported.objects.first().ok_or(BackendError::NotEightBit420)?;
        Ok(Self {
            size,
            modifier: object.drm_format_modifier,
            planes,
            fd: Arc::new(object.fd.try_clone()?),
            buffer: Arc::new(Buffer::OfOnePicture { coded }),
        })
    }

    /// The picture's size.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// The buffer, as a DMA-BUF. It is lent: a duplicate of it does not keep
    /// the picture, so whoever imports it keeps a clone of the picture
    /// until the GPU has finished reading.
    #[must_use]
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// How the buffer's memory is laid out, as DRM names it.
    #[must_use]
    pub const fn modifier(&self) -> u64 {
        self.modifier
    }

    /// Where the luma plane and then the chroma plane lie in the buffer.
    #[must_use]
    pub const fn planes(&self) -> [GpuPlane; 2] {
        self.planes
    }

    /// Copies the picture into memory, for a renderer that cannot import
    /// the buffer.
    ///
    /// # Errors
    ///
    /// [`DecoderError::Failed`] when VA-API cannot read the buffer back.
    pub fn download(&self) -> Result<Nv12Picture, DecoderError> {
        self.downloaded().map_err(|error| {
            DecoderError::Failed(BackendFailure {
                backend: BackendName::VaApi,
                error,
            })
        })
    }

    /// The picture, read back through VA-API.
    fn downloaded(&self) -> Result<Nv12Picture, BackendError> {
        match &*self.buffer {
            Buffer::Exported(frame) => {
                let frame = frame.download()?;
                Nv12Picture::from_packed(frame.data, self.size).ok_or(BackendError::NotEightBit420)
            }
            Buffer::OfOnePicture { coded } => {
                let bytes = vaapi_cros::read_back(self.fd(), *coded, self.size, self.modifier, self.planes)?;
                Nv12Picture::from_packed(bytes, self.size).ok_or(BackendError::NotEightBit420)
            }
        }
    }
}

/// How a packed 32-bit RGB picture's channels lie in memory, as DRM names
/// the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RgbLayout {
    /// `B G R X` in memory: an X server's 24-bit screen and windows.
    Xrgb8888,
    /// `B G R A` in memory: an X server's 32-bit windows.
    Argb8888,
}

impl RgbLayout {
    /// The layout's `DRM_FORMAT_*` code.
    #[expect(
        clippy::little_endian_bytes,
        reason = "a DRM format code is its four characters, little-endian"
    )]
    const fn drm_format(self) -> u32 {
        u32::from_le_bytes(*match self {
            Self::Xrgb8888 => b"XR24",
            Self::Argb8888 => b"AR24",
        })
    }
}

/// How many bytes a pixel of packed 32-bit RGB takes.
const RGB_PIXEL_BYTES: u32 = 4;

/// A packed RGB picture in one GPU buffer, which a hardware encoder reads
/// without a copy. Clones share the buffer.
#[derive(Clone)]
pub struct GpuRgbPicture {
    /// The buffer, described as VA-API imports it.
    buffer: Arc<DmaBuf>,
    /// The picture's size.
    size: Size,
}

impl fmt::Debug for GpuRgbPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuRgbPicture")
            .field("size", &self.size)
            .field("drm_format", &self.buffer.drm_format)
            .field("modifier", &self.buffer.modifier)
            .field("planes", &self.buffer.planes)
            .finish_non_exhaustive()
    }
}

impl GpuRgbPicture {
    /// The picture of `size` in the buffer `fd`, its pixels in `layout`,
    /// laid out by `modifier`, its rows where `plane` says.
    ///
    /// # Errors
    ///
    /// [`BackendError::RgbRowTooLong`] when a row of `size` is longer than
    /// the plane's pitch.
    pub fn new(
        fd: OwnedFd,
        size: Size,
        layout: RgbLayout,
        modifier: u64,
        plane: GpuPlane,
    ) -> Result<Self, BackendError> {
        let row = size.width().saturating_mul(RGB_PIXEL_BYTES);
        if plane.pitch < row {
            return Err(BackendError::RgbRowTooLong {
                pitch: plane.pitch,
                row,
            });
        }
        Ok(Self {
            buffer: Arc::new(DmaBuf {
                drm_format: layout.drm_format(),
                modifier,
                width: size.width(),
                height: size.height(),
                planes: vec![Plane {
                    offset: plane.offset,
                    pitch: plane.pitch,
                }],
                fd,
                color: None,
            }),
            size,
        })
    }

    /// The picture's size.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// The buffer, as the VA-API encoder takes it.
    pub(crate) fn dma_buf(&self) -> Arc<DmaBuf> {
        Arc::clone(&self.buffer)
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs::File;

    use super::*;

    #[test]
    fn an_rgb_pitch_shorter_than_a_row_is_refused() {
        let fd = OwnedFd::from(File::open("/dev/null").unwrap());
        let size = Size::new(1280, 720).unwrap();

        let made = GpuRgbPicture::new(fd, size, RgbLayout::Xrgb8888, 0, GpuPlane { offset: 0, pitch: 5116 });

        assert!(matches!(
            made,
            Err(BackendError::RgbRowTooLong { pitch: 5116, row: 5120 })
        ));
    }
}
