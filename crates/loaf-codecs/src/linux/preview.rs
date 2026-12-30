//! Small NV12 pictures of GPU RGB pictures, scaled and converted on the
//! GPU's video processor, for a renderer to draw without a copy.

use alloc::sync::Arc;
use std::path::Path;

use kodecs_vaapi::dmabuf::DmaBuf;
use kodecs_vaapi::vpp::Processor;
use kodecs_vaapi::{Color, Surface};

use crate::error::BackendError;
use crate::linux::gpu_picture::{GpuNv12Picture, GpuRgbPicture};
use crate::picture::Size;

/// Makes previews of GPU RGB pictures. It keeps the buffer it read last
/// imported, so a capture that hands over the same buffer each frame
/// imports it once.
pub struct Previewer {
    /// The video processor.
    processor: Processor,
    /// The buffer read last, as the processor imported it.
    imported: Option<(Arc<DmaBuf>, Surface<DmaBuf>)>,
}

impl Previewer {
    /// Opens the GPU at the render node `device`, which holds the pictures
    /// it is given.
    ///
    /// # Errors
    ///
    /// [`BackendError::VaApi`] when its VA-API driver doesn't process
    /// video.
    pub fn open_on(device: &Path) -> Result<Self, BackendError> {
        Ok(Self {
            processor: Processor::new(device)?,
            imported: None,
        })
    }

    /// `picture` scaled to `size` and converted to NV12 in BT.709's limited
    /// range.
    ///
    /// # Errors
    ///
    /// [`BackendError::VaApi`] when the buffer doesn't import, and
    /// [`BackendError::VideoProcessor`] when the processor refuses or fails
    /// the conversion.
    pub fn preview(&mut self, picture: &GpuRgbPicture, size: Size) -> Result<GpuNv12Picture, BackendError> {
        let buffer = picture.dma_buf();
        let source = match self.imported.take() {
            Some((held, surface)) if Arc::ptr_eq(&held, &buffer) => (held, surface),
            _ => {
                let surface = self.processor.import(duplicate(&buffer)?)?;
                (buffer, surface)
            }
        };
        let preview = self
            .processor
            .resize(&source.1, (size.width(), size.height()), None, Some(Color::BT709))
            .map_err(BackendError::VideoProcessor);
        self.imported = Some(source);
        GpuNv12Picture::from_exported(preview?)
    }
}

/// Another description of `buffer`, with a handle of its own on it.
fn duplicate(buffer: &DmaBuf) -> Result<DmaBuf, BackendError> {
    Ok(DmaBuf {
        drm_format: buffer.drm_format,
        modifier: buffer.modifier,
        width: buffer.width,
        height: buffer.height,
        planes: buffer.planes.clone(),
        fd: buffer.fd.try_clone()?,
        color: buffer.color,
    })
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::samples::{assert_ramp, first_render_node, grey_ramp_on_the_gpu};

    #[test]
    #[ignore = "needs a GPU"]
    fn a_preview_is_the_picture_at_its_size() {
        let picture = grey_ramp_on_the_gpu(Size::new(1920, 1080).unwrap());
        let size = Size::new(640, 360).unwrap();
        let mut previewer = Previewer::open_on(&first_render_node()).unwrap();

        let preview = previewer.preview(&picture, size).unwrap().download().unwrap();

        assert_eq!(preview.size(), size);
        let luma = preview.luma();
        let stride = usize::try_from(luma.stride()).unwrap();
        let rows: Vec<Vec<u8>> = luma
            .bytes()
            .chunks(stride)
            .take(360)
            .map(|row| row[..640].to_vec())
            .collect();
        assert_ramp(&rows);
    }

    #[test]
    fn a_render_node_that_is_not_there_makes_no_previews() {
        assert!(Previewer::open_on(Path::new("/dev/dri/no-such-render-node")).is_err());
    }
}
