//! The fork's video frames drawn from a GPU buffer, by the wgpu renderer on
//! Vulkan: pictures VA-API decoded, imported without a copy.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::fs::File;
use std::os::fd::{AsFd as _, BorrowedFd};

use gpui::{
    Bounds, ContentMask, Corners, DevicePixels, GpuNv12, Nv12Planes, PaintSurface, PlatformHeadlessRenderer as _,
    ScaledPixels, Scene, VideoFrame, VideoRotation, VideoStream, YuvMatrix, YuvRange, point, size,
};
use gpui_wgpu::WgpuHeadlessRenderer;
use loaf_codecs::{
    Bitrate, CapturedPicture, Codec, Colour, Decoded, DecodedPicture, Decoder, Encoder, EncoderConfig, FrameRate,
    GpuNv12Picture, Keyframe, Matrix, Nv12Picture, Plane, Range, Size, Timestamp,
};

/// The width of the pictures.
const WIDTH: u32 = 640;
/// The height of the pictures: not a whole number of macroblocks, so the
/// buffer has rows below the picture.
const HEIGHT: u32 = 360;

/// A decoded picture in its GPU buffer, which counts itself in `dropped`
/// when the last holder lets go.
struct OnTheGpu {
    /// The picture.
    picture: GpuNv12Picture,
    /// How many of these have been dropped.
    dropped: Arc<AtomicUsize>,
}

impl GpuNv12 for OnTheGpu {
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
        let plane = self.picture.planes()[index];
        (plane.offset, plane.pitch)
    }

    fn mark_not_imported(&self) {}
}

/// What claims to be a picture in a GPU buffer and holds a file that is
/// none, which keeps in `told` whether the renderer said it wasn't
/// imported.
struct NoBuffer {
    /// The file that is no GPU buffer.
    file: File,
    /// Whether the renderer said the picture wasn't imported.
    told: Arc<AtomicBool>,
}

impl GpuNv12 for NoBuffer {
    fn width(&self) -> u32 {
        WIDTH
    }

    fn height(&self) -> u32 {
        HEIGHT
    }

    fn fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }

    fn modifier(&self) -> u64 {
        // Rows one after another, as DRM names it.
        0
    }

    fn plane(&self, index: usize) -> (u32, u32) {
        (if index == 0 { 0 } else { WIDTH.strict_mul(HEIGHT) }, WIDTH)
    }

    fn mark_not_imported(&self) {
        self.told.store(true, Ordering::SeqCst);
    }
}

impl Drop for OnTheGpu {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

/// A picture read back from its GPU buffer.
struct InMemory(Nv12Picture);

impl Nv12Planes for InMemory {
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

/// The colour the pictures here are made in, and drawn in.
const BT709: Colour = Colour::new(Matrix::Bt709, Range::Limited);

/// A picture whose luma rises left to right from `darkest`, with colour
/// that changes top to bottom.
fn source(darkest: u8) -> CapturedPicture {
    let luma: Vec<u8> = (0..HEIGHT)
        .flat_map(|_| {
            (0..WIDTH).map(move |x| darkest.strict_add(u8::try_from(x.strict_mul(120).strict_div(WIDTH)).unwrap()))
        })
        .collect();
    let chroma: Vec<u8> = (0..HEIGHT.strict_div(2))
        .flat_map(|y| {
            let blue = u8::try_from(y.strict_mul(200).strict_div(HEIGHT).strict_add(60)).unwrap();
            (0..WIDTH.strict_div(2)).flat_map(move |_| [blue, 255_u8.strict_sub(blue)])
        })
        .collect();
    let picture = Nv12Picture::new(
        Size::new(WIDTH, HEIGHT).unwrap(),
        BT709,
        Plane::new(luma.into(), WIDTH),
        Plane::new(chroma.into(), WIDTH),
    );
    CapturedPicture::Nv12(picture.unwrap())
}

/// Two pictures the GPU decoded from an H.264 stream of two different
/// pictures, still in their buffers.
fn decoded() -> [GpuNv12Picture; 2] {
    let config = EncoderConfig::new(
        Size::new(WIDTH, HEIGHT).unwrap(),
        BT709,
        FrameRate::new(30).unwrap(),
        Bitrate::new(4_000_000).unwrap(),
    );
    let mut encoder = Encoder::open(config).unwrap();
    let mut decoder = Decoder::open(Codec::H264).unwrap();
    [40, 100].map(|darkest| {
        let frame = encoder.encode(&source(darkest), Keyframe::AsNeeded).unwrap().unwrap();
        match decoder
            .decode(&frame.data, frame.kind, Timestamp::from_micros(0))
            .unwrap()
        {
            Decoded::Picture(DecodedPicture::Gpu(picture)) => picture,
            other @ (Decoded::Picture(_) | Decoded::Pending | Decoded::NeedsKeyframe) => {
                panic!("expected a picture on the GPU, got {other:?}")
            }
        }
    })
}

/// `frame` drawn whole over an image of the pictures' size.
fn surface(frame: Arc<VideoFrame>) -> PaintSurface {
    let bounds = Bounds {
        origin: point(ScaledPixels(0.0), ScaledPixels(0.0)),
        size: size(ScaledPixels(640.0), ScaledPixels(360.0)),
    };
    PaintSurface {
        order: 0,
        bounds,
        content_mask: ContentMask { bounds },
        source: frame.into(),
        picture_bounds: bounds,
        corner_radii: Corners::default(),
        mirrored: false,
    }
}

/// The pixels of an image of `surfaces`, of the pictures' size.
fn pixels_of(renderer: &mut WgpuHeadlessRenderer, surfaces: impl IntoIterator<Item = PaintSurface>) -> Vec<[u8; 4]> {
    let mut scene = Scene::default();
    for surface in surfaces {
        scene.insert_primitive(surface);
    }
    scene.finish();
    renderer
        .render_scene_to_image(
            &scene,
            size(
                DevicePixels(i32::try_from(WIDTH).unwrap()),
                DevicePixels(i32::try_from(HEIGHT).unwrap()),
            ),
        )
        .unwrap()
        .pixels()
        .map(|pixel| pixel.0)
        .collect()
}

/// The next frame of `stream`: `picture` in its GPU buffer.
fn gpu_frame(stream: &VideoStream, picture: GpuNv12Picture, dropped: &Arc<AtomicUsize>) -> Arc<VideoFrame> {
    let on_the_gpu = OnTheGpu {
        picture,
        dropped: Arc::clone(dropped),
    };
    stream
        .gpu_nv12_frame(
            Arc::new(on_the_gpu),
            YuvMatrix::Bt709,
            YuvRange::Limited,
            VideoRotation::None,
        )
        .unwrap()
}

#[test]
#[ignore = "needs a GPU with VA-API and Vulkan"]
fn a_gpu_nv12_frame_draws_the_same_pixels_as_its_download() {
    let mut renderer = WgpuHeadlessRenderer::new().unwrap();
    let [picture, _] = decoded();
    let downloaded = VideoStream::new()
        .nv12_frame(
            Arc::new(InMemory(picture.download().unwrap())),
            YuvMatrix::Bt709,
            YuvRange::Limited,
            VideoRotation::None,
        )
        .unwrap();
    let wanted = pixels_of(&mut renderer, [surface(downloaded)]);
    let bare = pixels_of(&mut renderer, []);

    let imported = gpu_frame(&VideoStream::new(), picture, &Arc::default());
    let drawn = pixels_of(&mut renderer, [surface(imported)]);

    assert_ne!(wanted, bare, "the downloaded picture drew nothing");
    let apart = drawn
        .iter()
        .zip(&wanted)
        .filter(|(pixel, other)| {
            pixel
                .iter()
                .zip(*other)
                .any(|(channel, wanted)| channel.abs_diff(*wanted) > 1)
        })
        .count();
    assert_eq!(apart, 0, "pixels more than 1 from the downloaded picture's");
}

#[test]
#[ignore = "needs a GPU with VA-API and Vulkan"]
fn a_gpu_frame_is_kept_until_replaced() {
    let mut renderer = WgpuHeadlessRenderer::new().unwrap();
    let [first, second] = decoded();
    let stream = VideoStream::new();
    let dropped = Arc::new(AtomicUsize::new(0));

    pixels_of(&mut renderer, [surface(gpu_frame(&stream, first, &dropped))]);
    let after_the_first = dropped.load(Ordering::SeqCst);
    pixels_of(&mut renderer, [surface(gpu_frame(&stream, second, &dropped))]);
    let after_the_second = dropped.load(Ordering::SeqCst);
    pixels_of(&mut renderer, []);
    let after_the_stream_left = dropped.load(Ordering::SeqCst);

    assert_eq!((after_the_first, after_the_second, after_the_stream_left), (0, 1, 2));
}

#[test]
#[ignore = "needs a GPU with VA-API and Vulkan"]
fn a_newer_gpu_frame_replaces_the_picture() {
    let mut renderer = WgpuHeadlessRenderer::new().unwrap();
    let [first, second] = decoded();
    let stream = VideoStream::new();
    let middle = usize::try_from(HEIGHT.strict_div(2).strict_mul(WIDTH).strict_add(WIDTH.strict_div(2))).unwrap();

    let darker = pixels_of(&mut renderer, [surface(gpu_frame(&stream, first, &Arc::default()))])[middle];
    let lighter = pixels_of(&mut renderer, [surface(gpu_frame(&stream, second, &Arc::default()))])[middle];

    // The second picture's luma is 60 above the first's everywhere.
    assert!(lighter[1] > darker[1].strict_add(40), "{lighter:?} after {darker:?}");
}

#[test]
#[ignore = "needs a GPU with Vulkan"]
fn a_gpu_frame_that_isnt_imported_draws_nothing_and_tells_its_maker() {
    let mut renderer = WgpuHeadlessRenderer::new().unwrap();
    let told = Arc::new(AtomicBool::new(false));
    let no_buffer = NoBuffer {
        file: File::open("/dev/null").unwrap(),
        told: Arc::clone(&told),
    };
    let frame = VideoStream::new()
        .gpu_nv12_frame(
            Arc::new(no_buffer),
            YuvMatrix::Bt709,
            YuvRange::Limited,
            VideoRotation::None,
        )
        .unwrap();
    let bare = pixels_of(&mut renderer, []);

    let drawn = pixels_of(&mut renderer, [surface(frame)]);

    assert!(drawn == bare, "a picture that wasn't imported drew something");
    assert!(told.load(Ordering::SeqCst));
}
