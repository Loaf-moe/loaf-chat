//! A decoded picture that stays in the GPU buffer the decoder wrote it
//! into.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use std::os::fd::BorrowedFd;

use kodecs_vaapi::decode::ExportedFrame;

use crate::backend::BackendName;
use crate::error::{BackendError, BackendFailure, DecoderError};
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
    /// The decoder's export of the surface, which holds the surface.
    frame: Arc<ExportedFrame>,
    /// The picture's size.
    size: Size,
    /// How the buffer's memory is laid out, as DRM names it.
    modifier: u64,
    /// The luma plane, then the chroma plane.
    planes: [GpuPlane; 2],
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

impl GpuNv12Picture {
    /// The picture `frame` exports, when it is one buffer holding a luma
    /// and a chroma plane.
    pub(crate) fn from_exported(frame: ExportedFrame) -> Result<Self, BackendError> {
        let planes: Vec<(u8, GpuPlane)> = frame
            .layers()
            .iter()
            .flat_map(|layer| {
                let count = usize::try_from(layer.num_planes).unwrap_or(usize::MAX);
                layer
                    .object_index
                    .iter()
                    .zip(layer.offset.iter().zip(&layer.pitch))
                    .take(count)
                    .map(|(object, (offset, pitch))| {
                        (
                            *object,
                            GpuPlane {
                                offset: *offset,
                                pitch: *pitch,
                            },
                        )
                    })
            })
            .collect();
        let objects = frame.objects().len();
        let layout = BackendError::GpuLayout {
            buffers: objects,
            planes: planes.len(),
        };
        let (Some(object), [(0, luma), (0, chroma)], Some(size)) = (
            frame.objects().next().filter(|_| objects == 1),
            planes.as_slice(),
            Size::new(frame.width, frame.height),
        ) else {
            return Err(layout);
        };
        Ok(Self {
            size,
            modifier: object.modifier,
            planes: [*luma, *chroma],
            frame: Arc::new(frame),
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
        self.frame.objects().next().map(|object| object.fd)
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
        let frame = self.frame.download()?;
        let size = Size::new(frame.width, frame.height).ok_or(BackendError::NotEightBit420)?;
        let luma_bytes = usize::try_from(u64::from(frame.width).saturating_mul(u64::from(frame.height)))
            .ok()
            .ok_or(BackendError::NotEightBit420)?;
        let bytes = Arc::new(frame.data);
        let luma = Plane::lent_by(
            Rows {
                bytes: Arc::clone(&bytes),
                from: 0,
                to: luma_bytes,
            },
            frame.width,
        );
        let chroma = Plane::lent_by(
            Rows {
                to: bytes.len(),
                bytes,
                from: luma_bytes,
            },
            frame.width.next_multiple_of(2),
        );
        Nv12Picture::new(size, luma, chroma).ok_or(BackendError::NotEightBit420)
    }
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
