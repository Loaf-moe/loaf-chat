//! A captured frame made into the NV12 picture that is sent and drawn, at
//! the size the share's quality asks for: on the GPU where VA-API converts
//! the desktop's buffers, and in memory everywhere else.

use livekit::webrtc::video_frame::NV12Buffer;
use loaf_codecs::{
    BackendError, CapturedPicture, Colour, GpuConverter, GpuNv12Picture, GpuPicture, Matrix, Nv12Picture, Range, Size,
};
use loaf_core::calls::ShareResolution;

use yuv::{
    BufferStoreMut, YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix, bgra_to_yuv_nv12,
    rgba_to_yuv_nv12,
};

use crate::platform::pipewire_video::{Buffers, NodeFrame, RgbLayout};

/// DRM's name for a buffer laid out as its driver chose, without saying
/// how: what a desktop allocates when asked for nothing else, and what the
/// same GPU's VA-API reads back from the buffer itself.
const DRIVERS_OWN_LAYOUT: u64 = 0x00ff_ffff_ffff_ffff;

/// DRM's name for a buffer whose rows lie one after another.
const ROWS_IN_ORDER: u64 = 0;

/// The colour a picture converted in memory is written in: BT.709 in
/// limited range, as the GPU's converter writes its own.
const WRITTEN: Colour = Colour::new(Matrix::Bt709, Range::Limited);

/// `size` without its last column or row where that side is odd: an
/// encoder takes even sides, and leaving one line out keeps every other
/// pixel where it was. A side of one pixel stays.
fn evened(size: Size) -> Size {
    // An even side has no lowest bit.
    Size::new(size.width() & !1, size.height() & !1).unwrap_or(size)
}

/// The size a picture of `content` is sent at under `resolution`: scaled
/// down to the resolution's rows keeping its shape, never up, with both
/// sides even as an encoder takes them.
pub(super) fn target_size(content: Size, resolution: ShareResolution) -> Size {
    // An even side has no lowest bit.
    let even = |side: u32| (side & !1).max(2);
    let rows = resolution.rows().map(u32::from);
    let (width, height) = match rows.filter(|rows| *rows < content.height()) {
        Some(rows) => {
            let width = u64::from(content.width())
                .saturating_mul(u64::from(rows))
                .checked_div(u64::from(content.height()))
                .and_then(|width| u32::try_from(width).ok());
            (width.unwrap_or_else(|| content.width()), rows)
        }
        None => (content.width(), content.height()),
    };
    Size::new(even(width), even(height)).unwrap_or(content)
}

/// What converts and scales a GPU buffer on the GPU.
pub(super) trait ConvertOnGpu: Sized {
    /// Opens it on this thread.
    fn open() -> Result<Self, BackendError>;

    /// `picture` as NV12 at `size`, in a GPU buffer of its own.
    fn convert(&self, picture: GpuPicture, size: Size) -> Result<GpuNv12Picture, BackendError>;
}

impl ConvertOnGpu for GpuConverter {
    fn open() -> Result<Self, BackendError> {
        Self::open()
    }

    fn convert(&self, picture: GpuPicture, size: Size) -> Result<GpuNv12Picture, BackendError> {
        Self::convert(self, picture, size)
    }
}

/// Why a frame gave no picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotMade {
    /// The GPU doesn't convert the desktop's buffers: the capture takes
    /// buffers in memory from here on.
    TakeMemoryBuffers,
    /// The frame's memory doesn't hold the picture it describes.
    NotAPicture,
}

/// Makes each captured frame into a picture. It belongs to the thread the
/// frames arrive on.
pub(super) struct PictureMaker<Converter = GpuConverter> {
    /// What converts on the GPU; `None` when nothing opened, and once it
    /// didn't take a buffer.
    on_gpu: Option<Converter>,
}

impl<Converter: ConvertOnGpu> PictureMaker<Converter> {
    /// A maker for this thread, with the GPU's conversion opened where
    /// the machine has one.
    pub(super) fn open() -> Self {
        let on_gpu = Converter::open()
            .map_err(|error| {
                tracing::info!(%error, "no GPU here converts the screen's buffers: they are taken in memory");
            })
            .ok();
        Self { on_gpu }
    }

    /// The buffers to ask a desktop for: GPU buffers in the layouts VA-API
    /// imports where the GPU converts them, and memory everywhere else.
    pub(super) fn wanted_buffers(&self) -> Buffers {
        match self.on_gpu {
            Some(_) => Buffers::Gpu {
                modifiers: vec![DRIVERS_OWN_LAYOUT, ROWS_IN_ORDER],
            },
            None => Buffers::Memory,
        }
    }

    /// The picture of `frame`, at the size `resolution` gives its content
    /// less an odd last column or row. A GPU buffer is converted and
    /// scaled on the GPU, and the first one that isn't is logged.
    ///
    /// # Errors
    ///
    /// [`NotMade::TakeMemoryBuffers`] for a GPU buffer this machine doesn't
    /// convert, and [`NotMade::NotAPicture`] for memory too short for its
    /// picture.
    pub(super) fn make(
        &mut self,
        frame: NodeFrame<'_>,
        resolution: ShareResolution,
    ) -> Result<CapturedPicture, NotMade> {
        match frame {
            NodeFrame::Gpu(picture) => {
                let content = evened(picture.size());
                let target = target_size(content, resolution);
                self.convert_on_gpu(picture.cropped_to(content), target)
                    .map(CapturedPicture::GpuNv12)
            }
            NodeFrame::Memory {
                layout,
                size,
                stride,
                pixels,
            } => {
                let content = evened(size);
                nv12_of(layout, content, stride, pixels, target_size(content, resolution))
                    .map(CapturedPicture::Nv12)
                    .ok_or(NotMade::NotAPicture)
            }
            // A screen is asked for RGB, so a camera's layout is none of its.
            NodeFrame::Nv12 {
                size: _,
                colour: _,
                luma_stride: _,
                chroma_stride: _,
                luma: _,
                chroma: _,
            }
            | NodeFrame::Yuy2 {
                size: _,
                colour: _,
                stride: _,
                pixels: _,
            } => Err(NotMade::NotAPicture),
        }
    }

    /// `picture` as NV12 at `target`, converted on the GPU.
    fn convert_on_gpu(&mut self, picture: GpuPicture, target: Size) -> Result<GpuNv12Picture, NotMade> {
        let Some(converter) = &self.on_gpu else {
            return Err(NotMade::TakeMemoryBuffers);
        };
        converter.convert(picture, target).map_err(|error| {
            tracing::warn!(%error, "the GPU didn't convert the screen's buffer: buffers are taken in memory");
            self.on_gpu = None;
            NotMade::TakeMemoryBuffers
        })
    }
}

/// The NV12 picture, at `target`, of `pixels`: rows of `layout` pixels
/// `stride` bytes apart that hold a picture of `size`. They are converted
/// in one pass (BT.709, limited range, as the picture is drawn and
/// labelled), into memory whose rows are packed as a GPU's encoder takes
/// them; a smaller `target` costs a second pass that scales, and a third
/// that packs the rows. `None` when `pixels` ends before the picture does.
fn nv12_of(layout: RgbLayout, size: Size, stride: u32, pixels: &[u8], target: Size) -> Option<Nv12Picture> {
    let (width, height) = (size.width(), size.height());
    let convert = match layout {
        RgbLayout::Bgrx | RgbLayout::Bgra => bgra_to_yuv_nv12,
        RgbLayout::Rgbx | RgbLayout::Rgba => rgba_to_yuv_nv12,
    };
    // Refuses memory that ends before the picture's last pixel.
    let convert_into = |luma: &mut [u8], luma_stride: u32, chroma: &mut [u8], chroma_stride: u32| {
        let mut planes = YuvBiPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(luma),
            y_stride: luma_stride,
            uv_plane: BufferStoreMut::Borrowed(chroma),
            uv_stride: chroma_stride,
            width,
            height,
        };
        convert(
            &mut planes,
            pixels,
            stride,
            // The colour `WRITTEN` names.
            YuvRange::Limited,
            YuvStandardMatrix::Bt709,
            YuvConversionMode::Balanced,
        )
        .ok()
    };
    if target == size {
        let luma_bytes = usize::try_from(u64::from(width).checked_mul(u64::from(height))?).ok()?;
        let chroma_stride = width.div_ceil(2).checked_mul(2)?;
        let chroma_bytes =
            usize::try_from(u64::from(chroma_stride).checked_mul(u64::from(height.div_ceil(2)))?).ok()?;
        let mut packed = vec![0; luma_bytes.checked_add(chroma_bytes)?];
        let (luma, chroma) = packed.split_at_mut(luma_bytes);
        convert_into(luma, width, chroma, chroma_stride)?;
        return Nv12Picture::from_packed(packed, size, WRITTEN);
    }
    let mut whole = NV12Buffer::new(width, height);
    let (luma_stride, chroma_stride) = whole.strides();
    let (luma, chroma) = whole.data_mut();
    convert_into(luma, luma_stride, chroma, chroma_stride)?;
    let scaled = whole.scale(
        i32::try_from(target.width()).ok()?,
        i32::try_from(target.height()).ok()?,
    );
    let (luma_stride, chroma_stride) = scaled.strides();
    let (luma, chroma) = scaled.data();
    // A target's sides are even, so its chroma rows are as long as luma's.
    let mut packed = rows_packed(luma, luma_stride, target.width(), target.height())?;
    packed.extend(rows_packed(
        chroma,
        chroma_stride,
        target.width(),
        target.height().div_ceil(2),
    )?);
    Nv12Picture::from_packed(packed, target, WRITTEN)
}

/// `count` rows of `row_bytes` bytes out of `rows`, where they lie
/// `stride` bytes apart, one after another; `None` when `rows` ends before
/// the last of them does.
fn rows_packed(rows: &[u8], stride: u32, row_bytes: u32, count: u32) -> Option<Vec<u8>> {
    let (stride, row_bytes) = (usize::try_from(stride).ok()?, usize::try_from(row_bytes).ok()?);
    let count = usize::try_from(count).ok()?;
    let mut packed = Vec::with_capacity(row_bytes.checked_mul(count)?);
    for row in rows.chunks(stride.max(1)).take(count) {
        packed.extend_from_slice(row.get(..row_bytes)?);
    }
    (stride >= row_bytes && packed.len() == row_bytes.checked_mul(count)?).then_some(packed)
}

#[cfg(test)]
mod unit_tests {
    use std::fs::File;
    use std::io;

    use loaf_codecs::{DrmFormat, GpuPlane};

    use super::*;

    /// A size of `width` by `height`.
    fn size(width: u32, height: u32) -> Size {
        Size::new(width, height).unwrap()
    }

    /// The red, green and blue of the four quarters of the test picture:
    /// red, green, blue and grey.
    const QUARTERS: [[u8; 3]; 4] = [[200, 30, 30], [30, 200, 30], [30, 30, 200], [128, 128, 128]];

    /// An 8 by 8 picture of [`QUARTERS`] in `layout`, its rows `stride`
    /// bytes apart, the last one ending with its pixels.
    #[expect(
        clippy::arithmetic_side_effects,
        clippy::integer_division,
        clippy::integer_division_remainder_used,
        reason = "positions in an 8 by 8 picture"
    )]
    fn quartered(layout: RgbLayout, stride: usize) -> Vec<u8> {
        let mut pixels = vec![0; stride * 7 + 32];
        for (row, column) in (0..8).flat_map(|row| (0..8).map(move |column| (row, column))) {
            let [red, green, blue] = QUARTERS[(row / 4) * 2 + column / 4];
            let pixel = match layout {
                RgbLayout::Bgrx | RgbLayout::Bgra => [blue, green, red, 255],
                RgbLayout::Rgbx | RgbLayout::Rgba => [red, green, blue, 255],
            };
            pixels[row * stride + column * 4..][..4].copy_from_slice(&pixel);
        }
        pixels
    }

    /// The luma and the two chroma samples of `[red, green, blue]` in
    /// BT.709's limited range.
    #[expect(
        clippy::float_arithmetic,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "the standard's own formula, for samples between 16 and 240"
    )]
    fn bt709([red, green, blue]: [u8; 3]) -> [u8; 3] {
        let [red, green, blue] = [f64::from(red), f64::from(green), f64::from(blue)];
        [
            16.0 + 0.1826 * red + 0.6142 * green + 0.0620 * blue,
            128.0 - 0.1006 * red - 0.3386 * green + 0.4392 * blue,
            128.0 + 0.4392 * red - 0.3989 * green - 0.0403 * blue,
        ]
        .map(|sample| sample.round() as u8)
    }

    /// Checks that `picture`, 8 by 8, holds [`QUARTERS`] within 2 of
    /// BT.709's samples.
    #[expect(
        clippy::arithmetic_side_effects,
        clippy::integer_division,
        clippy::integer_division_remainder_used,
        reason = "positions in an 8 by 8 picture"
    )]
    fn assert_quartered(picture: &Nv12Picture) {
        assert_eq!(picture.colour(), Colour::new(Matrix::Bt709, Range::Limited));
        let (luma, chroma) = (picture.luma(), picture.chroma());
        for (quarter, colour) in QUARTERS.into_iter().enumerate() {
            let [wanted_luma, wanted_blue, wanted_red] = bt709(colour);
            // A sample well inside the quarter.
            let (row, column) = ((quarter / 2) * 4 + 1, (quarter % 2) * 4 + 1);
            let luma_stride = usize::try_from(luma.stride()).unwrap();
            let chroma_stride = usize::try_from(chroma.stride()).unwrap();
            let got_luma = luma.bytes()[row * luma_stride + column];
            let &[got_blue, got_red] = &chroma.bytes()[(row / 2) * chroma_stride + (column / 2) * 2..][..2] else {
                panic!("quarter {quarter} has no chroma pair");
            };
            for (got, wanted) in [(got_luma, wanted_luma), (got_blue, wanted_blue), (got_red, wanted_red)] {
                assert!(got.abs_diff(wanted) <= 2, "quarter {quarter}: {got} for {wanted}");
            }
        }
    }

    #[test]
    fn a_target_never_exceeds_the_content() {
        assert_eq!(target_size(size(1280, 720), ShareResolution::P1080), size(1280, 720));
        assert_eq!(target_size(size(1920, 1080), ShareResolution::P1080), size(1920, 1080));
        assert_eq!(target_size(size(3840, 2160), ShareResolution::P1440), size(2560, 1440));
    }

    #[test]
    fn a_target_keeps_the_shape_with_even_sides() {
        assert_eq!(target_size(size(2560, 1080), ShareResolution::P720), size(1706, 720));
        assert_eq!(target_size(size(1080, 1920), ShareResolution::P720), size(404, 720));
    }

    #[test]
    fn source_keeps_the_content_size_made_even() {
        assert_eq!(target_size(size(3840, 2160), ShareResolution::Source), size(3840, 2160));
        assert_eq!(target_size(size(1281, 801), ShareResolution::Source), size(1280, 800));
        assert_eq!(target_size(size(1, 1), ShareResolution::Source), size(2, 2));
    }

    #[test]
    fn bgrx_is_converted_to_the_same_nv12_as_a_known_picture() {
        let pixels = quartered(RgbLayout::Bgrx, 40);
        // A whole stride for the last row too, as a desktop's buffer has.
        let mut padded = pixels.clone();
        padded.resize(40 * 8, 0);

        let picture = nv12_of(RgbLayout::Bgrx, size(8, 8), 40, &padded, size(8, 8)).unwrap();

        assert_eq!(picture.size(), size(8, 8));
        assert_quartered(&picture);
    }

    #[test]
    fn rgbx_is_converted_to_the_same_nv12_as_a_known_picture() {
        let mut pixels = quartered(RgbLayout::Rgbx, 32);
        pixels.resize(32 * 8, 0);

        assert_quartered(&nv12_of(RgbLayout::Rgbx, size(8, 8), 32, &pixels, size(8, 8)).unwrap());
    }

    #[test]
    fn a_last_row_that_ends_with_its_pixels_is_converted() {
        let pixels = quartered(RgbLayout::Bgra, 40);
        assert!(pixels.len() < 40 * 8);

        assert_quartered(&nv12_of(RgbLayout::Bgra, size(8, 8), 40, &pixels, size(8, 8)).unwrap());
    }

    #[test]
    fn memory_shorter_than_its_picture_gives_none() {
        let pixels = quartered(RgbLayout::Bgrx, 40);

        assert!(nv12_of(RgbLayout::Bgrx, size(8, 8), 40, &pixels[..200], size(8, 8)).is_none());
    }

    #[test]
    fn a_smaller_target_is_scaled_in_memory() {
        // 16 by 16 of one grey, sent at 8 by 8.
        let pixels = vec![128; 16 * 16 * 4];

        let picture = nv12_of(RgbLayout::Rgbx, size(16, 16), 64, &pixels, size(8, 8)).unwrap();

        assert_eq!(picture.size(), size(8, 8));
        let [luma, blue, red] = bt709([128, 128, 128]);
        assert_eq!(picture.luma().bytes().len(), 64);
        assert!(picture.luma().bytes().iter().all(|sample| sample.abs_diff(luma) <= 2));
        assert_eq!(picture.chroma().bytes().len(), 32);
        for pair @ [got_blue, got_red] in picture.chroma().bytes().as_chunks::<2>().0 {
            assert!(got_blue.abs_diff(blue) <= 2 && got_red.abs_diff(red) <= 2, "{pair:?}");
        }
    }

    #[test]
    fn an_odd_sided_frame_loses_its_last_row_and_column_and_is_not_scaled() {
        // 9 by 9, its columns black and white in turn: scaling would blend
        // them.
        let pixels: Vec<u8> = (0..9_u8)
            .flat_map(|_row| (0..9_u8).flat_map(|column| if column & 1 == 0 { [0; 4] } else { [255; 4] }))
            .collect();
        let frame = NodeFrame::Memory {
            layout: RgbLayout::Bgrx,
            size: size(9, 9),
            stride: 36,
            pixels: &pixels,
        };

        let made = PictureMaker::<Missing>::open().make(frame, ShareResolution::Source);

        let Ok(CapturedPicture::Nv12(picture)) = made else {
            panic!("expected a picture in memory, got {made:?}");
        };
        assert_eq!(picture.size(), size(8, 8));
        for pair @ [black, white] in picture.luma().bytes().as_chunks::<2>().0 {
            assert!(black.abs_diff(16) <= 2 && white.abs_diff(235) <= 2, "{pair:?}");
        }
    }

    /// A converter that takes no buffer, and counts the ones it was given.
    struct Refusing;

    impl ConvertOnGpu for Refusing {
        fn open() -> Result<Self, BackendError> {
            Ok(Self)
        }

        fn convert(&self, _picture: GpuPicture, _size: Size) -> Result<GpuNv12Picture, BackendError> {
            Err(BackendError::Io(io::Error::other(
                "the driver doesn't take this layout",
            )))
        }
    }

    /// A GPU of which nothing converts video.
    struct Missing;

    impl ConvertOnGpu for Missing {
        fn open() -> Result<Self, BackendError> {
            Err(BackendError::Io(io::Error::other("no render node")))
        }

        fn convert(&self, _picture: GpuPicture, _size: Size) -> Result<GpuNv12Picture, BackendError> {
            Err(BackendError::Io(io::Error::other("nothing opened")))
        }
    }

    /// A frame in a GPU buffer, 1280 by 720.
    fn gpu_frame() -> NodeFrame<'static> {
        let plane = GpuPlane { offset: 0, pitch: 5120 };
        let buffer = File::open("/dev/null").unwrap().into();
        NodeFrame::Gpu(GpuPicture::of_rgb(buffer, DrmFormat(0), DRIVERS_OWN_LAYOUT, size(1280, 720), &[plane]).unwrap())
    }

    #[test]
    fn a_gpu_frame_that_is_not_converted_asks_for_memory_buffers() {
        let mut refusing = PictureMaker::<Refusing>::open();
        let mut missing = PictureMaker::<Missing>::open();

        for _frame in 0_u8..2 {
            assert_eq!(
                refusing.make(gpu_frame(), ShareResolution::P720).unwrap_err(),
                NotMade::TakeMemoryBuffers
            );
            assert_eq!(
                missing.make(gpu_frame(), ShareResolution::P720).unwrap_err(),
                NotMade::TakeMemoryBuffers
            );
        }
        // The converter that refused one buffer is given no other.
        assert!(refusing.on_gpu.is_none());
    }

    #[test]
    fn gpu_buffers_are_asked_for_only_where_the_gpu_converts_them() {
        assert!(matches!(
            PictureMaker::<Refusing>::open().wanted_buffers(),
            Buffers::Gpu { modifiers: _ }
        ));
        assert_eq!(PictureMaker::<Missing>::open().wanted_buffers(), Buffers::Memory);
    }

    #[test]
    fn a_frame_in_memory_is_made_while_the_gpu_converts_nothing() {
        let mut maker = PictureMaker::<Missing>::open();
        let pixels = vec![128; 16 * 16 * 4];
        let frame = NodeFrame::Memory {
            layout: RgbLayout::Bgrx,
            size: size(16, 16),
            stride: 64,
            pixels: &pixels,
        };

        let picture = maker.make(frame, ShareResolution::Source).unwrap();

        assert_eq!(picture.size(), Some(size(16, 16)));
    }
}
