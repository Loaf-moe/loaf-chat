//! A captured picture in a GPU buffer, made NV12 at the size it is sent at
//! without leaving the GPU, through VA-API's video processor.

use kodecs_vaapi::{Color, vpp};

use crate::error::BackendError;
use crate::linux::gpu_picture::{GpuNv12Picture, GpuPicture};
use crate::picture::Size;

/// What converts and scales pictures on the GPU. It belongs to the thread
/// that opened it.
pub struct GpuConverter {
    /// VA-API's video processor, on the first GPU that has one.
    processor: vpp::Processor,
}

impl GpuConverter {
    /// Opens the converter on the first GPU whose driver converts video.
    ///
    /// # Errors
    ///
    /// [`BackendError::VaApi`] when no GPU here does.
    pub fn open() -> Result<Self, BackendError> {
        Ok(Self {
            processor: vpp::Processor::open()?,
        })
    }

    /// `picture` as NV12 at `size`, in a GPU buffer of its own. Nothing is
    /// copied to memory. The colours are written as a decoder takes a
    /// stream of that height to be.
    ///
    /// # Errors
    ///
    /// [`BackendError::VaApi`] when the driver does not import the buffer
    /// (a layout it doesn't take), and [`BackendError::VaApiConvert`] when
    /// it does not convert it, or `size` has an odd side.
    pub fn convert(&self, picture: GpuPicture, size: Size) -> Result<GpuNv12Picture, BackendError> {
        let surface = self.processor.import(picture.into_dma_buf())?;
        let converted = self
            .processor
            .resize(
                &surface,
                (size.width(), size.height()),
                None,
                // What the picture is drawn and sent as, whatever its rows.
                Some(Color::BT709),
            )
            .map_err(BackendError::VaApiConvert)?;
        GpuNv12Picture::from_exported(converted)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::backend::{DecoderBackend as _, EncoderBackend as _};
    use crate::encoder::{FrameKind, Keyframe};
    use crate::linux::gpu_picture::DrmFormat;
    use crate::linux::vaapi_h264::{VaApiH264Decoder, VaApiH264Encoder};
    use crate::picture::{CapturedPicture, DecodedPicture, Timestamp};
    use crate::samples::{assert_close, config, mean_of, software_stream};

    /// A picture the GPU decoded, 1280 by 720.
    fn decoded_on_the_gpu() -> GpuNv12Picture {
        let size = Size::new(1280, 720).unwrap();
        let mut decoder = VaApiH264Decoder::open().unwrap();
        let stream = software_stream(size, 1);
        match decoder.decode(&stream[0].data, Timestamp::from_micros(0)).unwrap() {
            Some(DecodedPicture::Gpu(picture)) => picture,
            other => panic!("expected a picture on the GPU, got {other:?}"),
        }
    }

    /// `picture`'s buffer as a captured one, laid out as `modifier` says.
    fn captured(picture: &GpuNv12Picture, modifier: u64) -> GpuPicture {
        GpuPicture::new(
            picture.fd().try_clone_to_owned().unwrap(),
            DrmFormat::NV12,
            modifier,
            picture.size(),
            &picture.planes(),
        )
        .unwrap()
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_gpu_buffer_is_scaled_to_nv12_on_the_gpu() {
        let source = decoded_on_the_gpu();
        let gpu = GpuConverter::open().unwrap();
        let size = Size::new(640, 360).unwrap();

        let scaled = gpu.convert(captured(&source, source.modifier()), size).unwrap();

        assert_eq!(scaled.size(), size);
        let (before, after) = (source.download().unwrap(), scaled.download().unwrap());
        let difference = mean_of(before.luma(), before.size()) - mean_of(after.luma(), after.size());
        assert!(difference.abs() < 4.0_f64, "the mean luma moved by {difference}");
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_converted_picture_is_encoded_from_its_gpu_buffer() {
        let source = decoded_on_the_gpu();
        let gpu = GpuConverter::open().unwrap();
        // 360 rows are not whole 16-row blocks, and 720 are.
        for size in [Size::new(640, 360).unwrap(), Size::new(1280, 720).unwrap()] {
            let scaled = gpu.convert(captured(&source, source.modifier()), size).unwrap();
            let mut encoder = VaApiH264Encoder::open(&config(size)).unwrap();
            let mut back = VaApiH264Decoder::open().unwrap();

            let frame = encoder
                .encode(&CapturedPicture::GpuNv12(scaled.clone()), Keyframe::Forced)
                .unwrap()
                .unwrap();

            assert_eq!(frame.kind, FrameKind::Key);
            let Some(DecodedPicture::Gpu(decoded)) = back.decode(&frame.data, Timestamp::from_micros(0)).unwrap()
            else {
                panic!("the frame at {size:?} gave no picture");
            };
            assert_close(&decoded.download().unwrap(), &scaled.download().unwrap());
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_buffer_the_driver_refuses_is_an_error_and_the_next_is_converted() {
        let source = decoded_on_the_gpu();
        let gpu = GpuConverter::open().unwrap();
        let size = Size::new(640, 360).unwrap();

        // No driver lays a buffer out this way.
        gpu.convert(captured(&source, u64::MAX - 1), size).unwrap_err();

        gpu.convert(captured(&source, source.modifier()), size).unwrap();
    }
}
