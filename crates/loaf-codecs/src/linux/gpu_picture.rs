//! A decoded picture that stays in the GPU buffer the decoder wrote it
//! into.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};

use kodecs_vaapi::decode::ExportedFrame;
use libva::DrmPrimeSurfaceDescriptor;

use crate::backend::BackendName;
use crate::error::{BackendError, BackendFailure, DecoderError};
use crate::linux::vaapi_cros;
use crate::picture::{Nv12Picture, Plane, Size};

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
    /// The picture's size.
    size: Size,
    /// How the buffer's memory is laid out, as DRM names it.
    modifier: u64,
    /// The luma plane, then the chroma plane.
    planes: [GpuPlane; 2],
}

/// The buffer a picture is in.
enum Buffer {
    /// The H.264 decoder's export of a surface, which holds the surface.
    Exported(ExportedFrame),
    /// A buffer no decoder writes into again, of a surface made for this
    /// one picture.
    Owned {
        /// The buffer.
        fd: OwnedFd,
        /// The size the surface was made at, which the picture's size lies within.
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
            buffer: Arc::new(Buffer::Owned {
                fd: object.fd.try_clone()?,
                coded,
            }),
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
    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        match &*self.buffer {
            Buffer::Exported(frame) => frame.objects().next().map(|object| object.fd),
            Buffer::Owned { fd, coded: _ } => Some(fd.as_fd()),
        }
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
                packed_nv12(frame.data, self.size)
            }
            Buffer::Owned { fd, coded } => {
                let bytes = vaapi_cros::read_back(fd.as_fd(), *coded, self.size, self.modifier, self.planes)?;
                packed_nv12(bytes, self.size)
            }
        }
    }
}

/// The picture of `size` whose rows `bytes` holds packed together: every
/// luma row, then every chroma row.
fn packed_nv12(bytes: Vec<u8>, size: Size) -> Result<Nv12Picture, BackendError> {
    let luma_bytes = usize::try_from(u64::from(size.width()).saturating_mul(u64::from(size.height())))
        .ok()
        .ok_or(BackendError::NotEightBit420)?;
    let bytes = Arc::new(bytes);
    let luma = Plane::lent_by(
        Rows {
            bytes: Arc::clone(&bytes),
            from: 0,
            to: luma_bytes,
        },
        size.width(),
    );
    let chroma = Plane::lent_by(
        Rows {
            to: bytes.len(),
            bytes,
            from: luma_bytes,
        },
        size.width().next_multiple_of(2),
    );
    Nv12Picture::new(size, luma, chroma).ok_or(BackendError::NotEightBit420)
}

/// One plane's rows inside a downloaded picture's bytes.
struct Rows {
    /// The whole picture.
    #[expect(
        clippy::rc_buffer,
        reason = "the Vec is the download's own memory, which an Arc<[u8]> would copy"
    )]
    bytes: Arc<Vec<u8>>,
    /// Where the plane starts.
    from: usize,
    /// Where the plane ends.
    to: usize,
}

impl AsRef<[u8]> for Rows {
    fn as_ref(&self) -> &[u8] {
        self.bytes.get(self.from..self.to).unwrap_or(&[])
    }
}
