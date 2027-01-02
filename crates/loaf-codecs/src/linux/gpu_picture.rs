//! A decoded picture that stays in the GPU buffer the decoder wrote it
//! into.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};

use kodecs_vaapi::decode::ExportedFrame;
use kodecs_vaapi::dmabuf::{self, DmaBuf};
use libva::DrmPrimeSurfaceDescriptor;

use crate::backend::BackendName;
use crate::colour::{Colour, Matrix, Range};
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

impl From<GpuPlane> for dmabuf::Plane {
    fn from(plane: GpuPlane) -> Self {
        Self {
            offset: plane.offset,
            pitch: plane.pitch,
        }
    }
}

/// A pixel format, as DRM's four-character code names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrmFormat(pub u32);

impl DrmFormat {
    /// Two planes: luma, then chroma pairs at half size each way: the
    /// letters "NV12", first letter in the lowest byte.
    pub const NV12: Self = Self(0x3231_564E);
}

impl TryFrom<Colour> for kodecs_vaapi::Color {
    type Error = BackendError;

    /// `colour` as VA-API's encoder and video processor are told it: they
    /// know BT.601 and BT.709.
    fn try_from(colour: Colour) -> Result<Self, BackendError> {
        let matrix = match colour.matrix {
            Matrix::Bt601 => kodecs_vaapi::Matrix::Bt601,
            Matrix::Bt709 => kodecs_vaapi::Matrix::Bt709,
            Matrix::Bt2020 | Matrix::Smpte240m => {
                return Err(BackendError::MatrixNotWritten { matrix: colour.matrix });
            }
        };
        Ok(Self {
            matrix,
            full_range: colour.range == Range::Full,
        })
    }
}

/// A captured picture in one GPU buffer, in whatever layout what captured
/// it chose (a desktop's packed RGB, a camera's YUV).
#[derive(Debug)]
pub struct GpuPicture {
    /// The buffer, as a DMA-BUF.
    fd: OwnedFd,
    /// The pixels' format.
    format: DrmFormat,
    /// How the buffer's memory is laid out, as DRM names it.
    modifier: u64,
    /// The picture's size.
    size: Size,
    /// The planes, in the format's order.
    planes: Vec<GpuPlane>,
    /// How its samples stand for colours, for luma and chroma; `None` for
    /// red, green and blue, which need no saying.
    colour: Option<Colour>,
}

impl GpuPicture {
    /// The picture of `size` in the buffer `fd`, whose pixels are the
    /// packed red, green and blue `format` laid out as `modifier` says, in
    /// `planes`; `None` unless there are one to four planes.
    #[must_use]
    pub fn of_rgb(fd: OwnedFd, format: DrmFormat, modifier: u64, size: Size, planes: &[GpuPlane]) -> Option<Self> {
        (1..=4).contains(&planes.len()).then(|| Self {
            fd,
            format,
            modifier,
            size,
            planes: planes.to_vec(),
            colour: None,
        })
    }

    /// The picture of `size` in the buffer `fd`, whose pixels are the luma
    /// and chroma `format` laid out as `modifier` says, in `planes`, and
    /// stand for colours as `colour` says; `None` unless there are one to
    /// four planes.
    #[must_use]
    pub fn of_yuv(
        fd: OwnedFd,
        format: DrmFormat,
        modifier: u64,
        size: Size,
        planes: &[GpuPlane],
        colour: Colour,
    ) -> Option<Self> {
        Self::of_rgb(fd, format, modifier, size, planes).map(|picture| Self {
            colour: Some(colour),
            ..picture
        })
    }

    /// The picture's size.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// The picture's top left corner, `size` large at most: its buffer is
    /// read no further.
    #[must_use]
    pub fn cropped_to(self, size: Size) -> Self {
        let within = Size::new(
            size.width().min(self.size.width()),
            size.height().min(self.size.height()),
        );
        Self {
            size: within.unwrap_or(self.size),
            ..self
        }
    }

    /// The picture as VA-API imports it.
    pub(crate) fn into_dma_buf(self) -> Result<DmaBuf, BackendError> {
        Ok(DmaBuf {
            drm_format: self.format.0,
            modifier: self.modifier,
            width: self.size.width(),
            height: self.size.height(),
            planes: self.planes.into_iter().map(Into::into).collect(),
            fd: self.fd,
            color: self.colour.map(TryInto::try_into).transpose()?,
        })
    }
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
    /// How its samples stand for colours.
    colour: Colour,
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
            .field("colour", &self.colour)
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
    /// and a chroma plane; its samples stand for colours as `colour` says.
    pub(crate) fn from_exported(frame: ExportedFrame, colour: Colour) -> Result<Self, BackendError> {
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
            colour,
            modifier: object.modifier,
            planes,
            fd: Arc::new(object.fd.try_clone_to_owned()?),
            buffer: Arc::new(Buffer::Exported(frame)),
        })
    }

    /// The picture of `size` in the surface `exported` describes, which was
    /// made at `coded` for this picture alone; its samples stand for
    /// colours as `colour` says. The picture keeps its own handle on the
    /// buffer.
    pub(crate) fn from_surface_export(
        exported: &DrmPrimeSurfaceDescriptor,
        size: Size,
        coded: Size,
        colour: Colour,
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
            colour,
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

    /// How the picture's samples stand for colours.
    #[must_use]
    pub const fn colour(&self) -> Colour {
        self.colour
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

    /// The picture as VA-API's encoder imports it, on a handle of its own.
    /// The buffer stays the picture's: whoever holds this keeps a clone of
    /// the picture until the GPU has finished reading.
    pub(crate) fn to_dma_buf(&self) -> Result<DmaBuf, BackendError> {
        Ok(DmaBuf {
            drm_format: DrmFormat::NV12.0,
            modifier: self.modifier,
            width: self.size.width(),
            height: self.size.height(),
            planes: self.planes.into_iter().map(Into::into).collect(),
            fd: self.fd.try_clone()?,
            // The encoder is opened for the picture's colour, so the
            // buffer's is the stream's and nothing is converted.
            color: None,
        })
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
    pub(crate) fn downloaded(&self) -> Result<Nv12Picture, BackendError> {
        match &*self.buffer {
            Buffer::Exported(frame) => {
                let frame = frame.download()?;
                Nv12Picture::from_packed(frame.data, self.size, self.colour).ok_or(BackendError::NotEightBit420)
            }
            Buffer::OfOnePicture { coded } => {
                let bytes = vaapi_cros::read_back(self.fd(), *coded, self.size, self.modifier, self.planes)?;
                Nv12Picture::from_packed(bytes, self.size, self.colour).ok_or(BackendError::NotEightBit420)
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs::File;

    use super::*;

    /// A captured picture of `planes` planes, in a handle that is no buffer.
    fn captured_with(planes: usize) -> Option<GpuPicture> {
        let plane = GpuPlane { offset: 0, pitch: 16 };
        let (handle, size) = (File::open("/dev/null").ok()?, Size::new(4, 2)?);
        GpuPicture::of_rgb(handle.into(), DrmFormat(0x3432_5258), 0, size, &vec![plane; planes])
    }

    #[test]
    fn a_gpu_picture_takes_one_to_four_planes() {
        assert!(captured_with(0).is_none());
        assert!(captured_with(1).is_some());
        assert!(captured_with(4).is_some());
        assert!(captured_with(5).is_none());
    }
}
