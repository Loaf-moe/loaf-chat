//! VP8, VP9 and AV1 decode through VA-API, with `cros-codecs` reading the
//! streams. Each picture is decoded into a surface VA-API makes for it,
//! whose buffer is the picture's own from then on.

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;
use core::fmt;
use std::fs::File;
use std::os::fd::BorrowedFd;
use std::sync::OnceLock;

use anyhow::anyhow;
use cros_codecs::decoder::stateless::av1::Av1;
use cros_codecs::decoder::stateless::vp8::Vp8;
use cros_codecs::decoder::stateless::vp9::Vp9;
use cros_codecs::decoder::stateless::{DecodeError, DynStatelessVideoDecoder, StatelessDecoder, StatelessVideoDecoder};
use cros_codecs::decoder::{BlockingMode, DecodedHandle as _, DecoderEvent};
use cros_codecs::video_frame::generic_dma_video_frame::GenericDmaVideoFrame;
use cros_codecs::video_frame::{ReadMapping, VideoFrame, WriteMapping};
use cros_codecs::{Fourcc, FrameLayout, PlaneLayout, Resolution};
use libva::{Display, DrmPrimeSurfaceDescriptor, Image, Surface, UsageHint, VAEntrypoint, VAProfile};

use crate::backend::{DecodeFailure, DecoderBackend};
use crate::colour::StreamColour;
use crate::error::BackendError;
use crate::linux::gpu_picture::{GpuNv12Picture, GpuPlane};
use crate::picture::{Codec, DecodedPicture, Size, Timestamp};

/// How many times one frame is offered to the decoder before the decoder
/// is taken to be stuck: it asks to be offered a frame again each time it
/// has events to hand over first.
const MOST_OFFERS: u8 = 64;

/// The sizes of the stream being decoded.
#[derive(Clone, Copy)]
struct StreamSizes {
    /// The size of the pictures shown.
    visible: Size,
    /// The size surfaces are made at, which is no smaller.
    coded: Size,
}

/// A frame `cros-codecs` decodes into: VA-API makes its surface when the
/// decoder asks for it, and the surface's buffer is exported at once.
struct VaFrame {
    /// The sizes of the stream when the frame was asked for.
    sizes: StreamSizes,
    /// The surface's export, once the surface is made.
    exported: OnceLock<DrmPrimeSurfaceDescriptor>,
}

impl fmt::Debug for VaFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaFrame")
            .field("visible", &self.sizes.visible)
            .field("coded", &self.sizes.coded)
            .finish_non_exhaustive()
    }
}

/// NV12, as VA-API and DRM both spell it.
fn nv12() -> Fourcc {
    Fourcc::from(b"NV12")
}

/// `size` as `cros-codecs` holds one.
fn resolution_of(size: Size) -> Resolution {
    Resolution {
        width: size.width(),
        height: size.height(),
    }
}

/// `count` as a length in memory.
fn length_of(count: u32) -> usize {
    usize::try_from(count).unwrap_or(usize::MAX)
}

#[expect(
    clippy::missing_trait_methods,
    reason = "what the trait works out from an NV12 frame's format and planes is right"
)]
impl VideoFrame for VaFrame {
    type MemDescriptor = ();
    type NativeHandle = Surface<()>;

    fn fourcc(&self) -> Fourcc {
        nv12()
    }

    fn resolution(&self) -> Resolution {
        resolution_of(self.sizes.visible)
    }

    fn get_plane_size(&self) -> Vec<usize> {
        let rows = length_of(self.sizes.coded.height());
        self.get_plane_pitch()
            .into_iter()
            .zip([rows, rows.div_ceil(2)])
            .map(|(pitch, plane_rows)| pitch.saturating_mul(plane_rows))
            .collect()
    }

    fn get_plane_pitch(&self) -> Vec<usize> {
        let coded_width = length_of(self.sizes.coded.width());
        let exported = self.exported.get().and_then(|export| export.layers.first());
        exported.map_or_else(
            || vec![coded_width, coded_width],
            |layer| layer.pitch.iter().take(2).map(|pitch| length_of(*pitch)).collect(),
        )
    }

    fn map<'frame>(&'frame self) -> Result<Box<dyn ReadMapping<'frame> + 'frame>, String> {
        Err(String::from(
            "a frame VA-API allocates is drawn or read back, not mapped",
        ))
    }

    fn map_mut<'frame>(&'frame mut self) -> Result<Box<dyn WriteMapping<'frame> + 'frame>, String> {
        Err(String::from(
            "a frame VA-API allocates is drawn or read back, not mapped",
        ))
    }

    fn to_native_handle(&self, display: &Rc<Display>) -> Result<Surface<()>, String> {
        let coded = self.sizes.coded;
        let surface = display
            .create_surfaces(
                libva::VA_RT_FORMAT_YUV420,
                Some(u32::from(nv12())),
                coded.width(),
                coded.height(),
                Some(UsageHint::USAGE_HINT_DECODER),
                vec![()],
            )
            .map_err(|error| alloc::format!("VA-API made no {coded:?} surface: {error}"))?
            .pop()
            .ok_or_else(|| String::from("VA-API made no surface"))?;
        let exported = surface
            .export_prime()
            .map_err(|error| alloc::format!("VA-API did not export the surface: {error}"))?;
        // A frame is asked for its surface once.
        self.exported.get_or_init(|| exported);
        Ok(surface)
    }
}

/// A VP8, VP9 or AV1 decoder on the GPU. Its pictures stay in the buffers
/// it decoded them into.
pub(crate) struct VaApiCrosDecoder {
    /// The decoder.
    decoder: DynStatelessVideoDecoder<VaFrame>,
    /// The sizes of the stream, once the decoder has read them.
    sizes: Cell<Option<StreamSizes>>,
}

impl VaApiCrosDecoder {
    /// Opens a decoder of `codec` on the first GPU with VA-API, when its
    /// driver decodes the codec.
    pub(crate) fn open(codec: Codec) -> Result<Self, BackendError> {
        let display = Display::open().ok_or_else(|| anyhow!("no DRM render node opens as a VA-API display"))?;
        let profile = match codec {
            Codec::Vp8 => VAProfile::VAProfileVP8Version0_3,
            Codec::Vp9 => VAProfile::VAProfileVP9Profile0,
            Codec::Av1 => VAProfile::VAProfileAV1Profile0,
            Codec::H264 => return Err(BackendError::NotOffered { codec }),
        };
        let offered = display
            .query_config_entrypoints(profile)
            .is_ok_and(|entrypoints| entrypoints.contains(&VAEntrypoint::VAEntrypointVLD));
        if !offered {
            return Err(BackendError::NotOffered { codec });
        }
        let blocking = BlockingMode::Blocking;
        let decoder =
            match codec {
                Codec::Vp8 => StatelessDecoder::<Vp8, _>::new_vaapi(display, blocking)
                    .map(StatelessVideoDecoder::into_trait_object),
                Codec::Vp9 => StatelessDecoder::<Vp9, _>::new_vaapi(display, blocking)
                    .map(StatelessVideoDecoder::into_trait_object),
                Codec::Av1 => StatelessDecoder::<Av1, _>::new_vaapi(display, blocking)
                    .map(StatelessVideoDecoder::into_trait_object),
                Codec::H264 => return Err(BackendError::NotOffered { codec }),
            }
            .map_err(anyhow::Error::from)?;
        Ok(Self {
            decoder,
            sizes: Cell::new(None),
        })
    }

    /// Opens a decoder as a backend.
    pub(crate) fn open_backend(codec: Codec) -> Result<Box<dyn DecoderBackend>, BackendError> {
        Ok(Box::new(Self::open(codec)?))
    }

    /// Takes what the decoder has to hand over: the stream's sizes when
    /// they change, and each finished picture, of which `latest` keeps the
    /// last.
    fn take_events(&mut self, latest: &mut Option<GpuNv12Picture>, colour: StreamColour) -> Result<(), BackendError> {
        while let Some(event) = self.decoder.next_event() {
            match event {
                DecoderEvent::FormatChanged => {
                    let sizes = self.decoder.stream_info().and_then(|info| {
                        Some(StreamSizes {
                            visible: Size::new(info.display_resolution.width, info.display_resolution.height)?,
                            coded: Size::new(info.coded_resolution.width, info.coded_resolution.height)?,
                        })
                    });
                    self.sizes.set(sizes);
                }
                DecoderEvent::FrameReady(handle) => {
                    handle.sync()?;
                    let frame = handle.video_frame();
                    let exported = frame
                        .exported
                        .get()
                        .ok_or_else(|| anyhow!("a decoded picture has no surface"))?;
                    *latest = Some(GpuNv12Picture::from_surface_export(
                        exported,
                        frame.sizes.visible,
                        frame.sizes.coded,
                        colour.of_pictures(frame.sizes.visible),
                    )?);
                }
            }
        }
        Ok(())
    }
}

impl DecoderBackend for VaApiCrosDecoder {
    fn decode(
        &mut self,
        access_unit: &[u8],
        at: Timestamp,
        colour: StreamColour,
    ) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let shown_at = u64::try_from(at.micros()).unwrap_or(0);
        let mut rest = access_unit;
        let mut latest = None;
        let mut offers = 0_u8;
        while !rest.is_empty() {
            offers = offers.saturating_add(1);
            if offers > MOST_OFFERS {
                let stuck = anyhow!("the decoder took none of a frame offered {MOST_OFFERS} times");
                return Err(DecodeFailure::Backend(stuck.into()));
            }
            let sizes = &self.sizes;
            let mut frame_for_a_picture = || {
                sizes.get().map(|stream| VaFrame {
                    sizes: stream,
                    exported: OnceLock::new(),
                })
            };
            match self.decoder.decode(shown_at, rest, &mut frame_for_a_picture) {
                Ok(taken) => rest = rest.get(taken..).unwrap_or(&[]),
                Err(DecodeError::CheckEvents | DecodeError::NotEnoughOutputBuffers(_)) => {
                    self.take_events(&mut latest, colour).map_err(DecodeFailure::Backend)?;
                }
                Err(DecodeError::ParseFrameError(error)) => {
                    tracing::debug!(%error, "VA-API took no picture from the bytes");
                    return Err(DecodeFailure::Malformed);
                }
                Err(error @ (DecodeError::DecoderError(_) | DecodeError::BackendError(_))) => {
                    return Err(DecodeFailure::Backend(anyhow::Error::from(error).into()));
                }
            }
        }
        self.take_events(&mut latest, colour).map_err(DecodeFailure::Backend)?;
        Ok(latest.map(DecodedPicture::Gpu))
    }
}

/// The picture of `visible` size in the buffer `fd`, read into memory with
/// its rows packed together: every luma row, then every chroma row. The
/// buffer is imported into a VA-API display opened for the read, since a
/// picture may be read on another thread than its decoder's and after it.
pub(crate) fn read_back(
    fd: BorrowedFd<'_>,
    coded: Size,
    visible: Size,
    modifier: u64,
    planes: [GpuPlane; 2],
) -> Result<Vec<u8>, BackendError> {
    let display = Display::open().ok_or_else(|| anyhow!("no DRM render node opens as a VA-API display"))?;
    let layout = FrameLayout {
        format: (nv12(), modifier),
        size: resolution_of(coded),
        planes: planes
            .iter()
            .map(|plane| PlaneLayout {
                buffer_index: 0,
                offset: length_of(plane.offset),
                stride: length_of(plane.pitch),
            })
            .collect(),
    };
    let imported = GenericDmaVideoFrame::new(vec![File::from(fd.try_clone_to_owned()?)], layout)
        .map_err(|error| anyhow!("the picture's buffer is not a frame: {error}"))?;
    let surface = imported
        .to_native_handle(&display)
        .map_err(|error| anyhow!("VA-API did not import the picture's buffer: {error}"))?;
    let format = display
        .query_image_formats()
        .map_err(anyhow::Error::from)?
        .into_iter()
        .find(|format| format.fourcc == u32::from(nv12()))
        .ok_or_else(|| anyhow!("VA-API reads no surface as NV12"))?;
    let coded_size = (coded.width(), coded.height());
    let image = Image::create_from(&surface, format, coded_size, coded_size).map_err(anyhow::Error::from)?;
    let described = *image.image();
    let bytes: &[u8] = image.as_ref();
    let mut packed = Vec::new();
    let rows = [
        (visible.width(), visible.height()),
        (visible.width().next_multiple_of(2), visible.height().div_ceil(2)),
    ];
    for ((row_bytes, plane_rows), (offset, pitch)) in rows
        .into_iter()
        .zip(described.offsets.into_iter().zip(described.pitches))
    {
        let plane = bytes.get(length_of(offset)..).unwrap_or(&[]);
        for row in plane.chunks(length_of(pitch).max(1)).take(length_of(plane_rows)) {
            packed.extend_from_slice(row.get(..length_of(row_bytes)).unwrap_or(row));
        }
    }
    Ok(packed)
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::backend::BackendName;
    use crate::colour::StreamColour;
    use crate::decoder::Decoder;
    use crate::picture::{I420Picture, Nv12Picture};
    use crate::samples;
    use crate::software::av1::Av1Decoder;
    use crate::software::vpx::VpxDecoder;

    /// The pictures `decoder` gives for the frames of `sample`, in memory.
    fn software_pictures(mut decoder: Box<dyn DecoderBackend>, sample: &[u8]) -> Vec<I420Picture> {
        samples::frames(sample)
            .into_iter()
            .filter_map(|frame| {
                match decoder
                    .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                    .unwrap()
                {
                    Some(DecodedPicture::I420(picture)) => Some(picture),
                    _ => None,
                }
            })
            .collect()
    }

    /// The pictures the GPU gives for the frames of `sample`.
    fn gpu_pictures(codec: Codec, sample: &[u8]) -> Vec<GpuNv12Picture> {
        let mut decoder = VaApiCrosDecoder::open(codec).unwrap();
        samples::frames(sample)
            .into_iter()
            .filter_map(|frame| {
                match decoder
                    .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                    .unwrap()
                {
                    Some(DecodedPicture::Gpu(picture)) => Some(picture),
                    _ => None,
                }
            })
            .collect()
    }

    /// Whether the GPU's picture has the luma the processor decoded.
    #[expect(clippy::float_arithmetic, reason = "the difference of two means")]
    fn assert_same_luma(gpu: &Nv12Picture, software: &I420Picture) {
        assert_eq!(gpu.size(), software.size());
        let on_gpu = samples::mean_of(gpu.luma(), gpu.size());
        let in_software = samples::mean_luma(software);
        assert!(
            (on_gpu - in_software).abs() < 0.01_f64,
            "mean luma {on_gpu} for {in_software}"
        );
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn vp9_and_av1_decode_on_vaapi() {
        let streams = [
            (Codec::Vp9, samples::VP9, VpxDecoder::open_backend(Codec::Vp9).unwrap()),
            (Codec::Av1, samples::AV1, Av1Decoder::open_backend().unwrap()),
        ];
        for (codec, sample, software) in streams {
            let wanted = software_pictures(software, sample);

            let pictures = gpu_pictures(codec, sample);

            assert_eq!(pictures.len(), samples::FRAMES, "{codec}");
            for (picture, software_picture) in pictures.iter().zip(&wanted) {
                assert_same_luma(&picture.download().unwrap(), software_picture);
            }
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_vp9_picture_outlives_its_decoder() {
        let wanted = software_pictures(VpxDecoder::open_backend(Codec::Vp9).unwrap(), samples::VP9);

        // The decoder is dropped inside.
        let pictures = gpu_pictures(Codec::Vp9, samples::VP9);

        assert_same_luma(&pictures[0].download().unwrap(), &wanted[0]);
    }

    #[test]
    #[ignore = "needs a GPU whose driver decodes no VP8, as AMD's"]
    fn a_codec_the_gpu_lacks_falls_to_software() {
        let refused = VaApiCrosDecoder::open(Codec::Vp8).err();

        let decoder = Decoder::open(Codec::Vp8).unwrap();

        assert!(
            matches!(refused, Some(BackendError::NotOffered { codec: Codec::Vp8 })),
            "{refused:?}"
        );
        assert_eq!(decoder.backend(), BackendName::Software);
    }
}
