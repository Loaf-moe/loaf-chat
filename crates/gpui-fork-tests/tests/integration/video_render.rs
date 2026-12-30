//! The fork's video frames as each renderer draws them: the Metal renderer,
//! and the wgpu renderer running on Metal. Every test draws a frame of four
//! colour bars to an image and reads pixels back.

use alloc::sync::Arc;
use core::iter;

use gpui::{
    Bounds, ContentMask, Corners, DevicePixels, PaintSurface, PlatformHeadlessRenderer, ScaledPixels, Scene,
    VideoFrame, VideoRotation, VideoStream, YuvMatrix, YuvRange, point, size,
};
use gpui_apple::metal_renderer::MetalHeadlessRenderer;
use gpui_wgpu::WgpuHeadlessRenderer;

use super::video::Owned;

/// A colour, and the same colour in BT.709 limited-range Y, U and V.
#[derive(Clone, Copy)]
struct Bar {
    /// Red, green and blue.
    rgb: [u8; 3],
    /// Y, U and V.
    yuv: [u8; 3],
}

/// Red, green, blue and grey, left to right.
const BARS: [Bar; 4] = [
    Bar {
        rgb: [200, 40, 40],
        yuv: [80, 112, 198],
    },
    Bar {
        rgb: [40, 200, 40],
        yuv: [149, 74, 64],
    },
    Bar {
        rgb: [40, 40, 200],
        yuv: [60, 198, 122],
    },
    Bar {
        rgb: [220, 220, 220],
        yuv: [205, 128, 128],
    },
];

/// How far a drawn channel may sit from its colour: Y, U and V are whole
/// numbers, so a colour does not come back exactly.
const TOLERANCE: u8 = 3;

/// A frame of `bars` side by side, each `bar_width` wide (an even number)
/// and `height` tall.
fn bars_of(bars: [Bar; 4], bar_width: u32, height: u32) -> Owned {
    let plane = |channel: usize, bar_width: u32, rows: u32| {
        let row = bars
            .iter()
            .flat_map(|bar| iter::repeat_n(bar.yuv[channel], usize::try_from(bar_width).unwrap()));
        let pixels = iter::repeat_n(row, usize::try_from(rows).unwrap()).flatten().collect();
        (pixels, bar_width.strict_mul(4))
    };
    let (chroma_width, chroma_rows) = (bar_width.midpoint(0), height.div_ceil(2));
    Owned::new(
        bar_width.strict_mul(4),
        height,
        [
            plane(0, bar_width, height),
            plane(1, chroma_width, chroma_rows),
            plane(2, chroma_width, chroma_rows),
        ],
    )
}

/// The next frame of `stream`: `bars` at 64 by 32, turned by `rotation`.
fn frame_of(stream: &VideoStream, bars: [Bar; 4], rotation: VideoRotation) -> Arc<VideoFrame> {
    stream
        .frame(
            Arc::new(bars_of(bars, 16, 32)),
            YuvMatrix::Bt709,
            YuvRange::Limited,
            rotation,
        )
        .unwrap()
}

/// The next upright frame of `stream`, holding [`BARS`].
fn bars(stream: &VideoStream) -> Arc<VideoFrame> {
    frame_of(stream, BARS, VideoRotation::None)
}

/// A rectangle in the image's pixels.
fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
    Bounds {
        origin: point(ScaledPixels(x), ScaledPixels(y)),
        size: size(ScaledPixels(width), ScaledPixels(height)),
    }
}

/// `frame` drawn whole over `bounds`, square-cornered and not mirrored.
fn surface(frame: Arc<VideoFrame>, bounds: Bounds<ScaledPixels>) -> PaintSurface {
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

/// Each renderer, by name.
fn renderers() -> [(&'static str, Box<dyn PlatformHeadlessRenderer>); 2] {
    [
        ("Metal", Box::new(MetalHeadlessRenderer::new().unwrap())),
        ("wgpu", Box::new(WgpuHeadlessRenderer::new().unwrap())),
    ]
}

/// The pixels of a `width` by `height` image of `surfaces`, row after row.
fn pixels_of(
    renderer: &mut dyn PlatformHeadlessRenderer,
    surfaces: impl IntoIterator<Item = PaintSurface>,
    (width, height): (i32, i32),
) -> Vec<[u8; 4]> {
    let mut scene = Scene::default();
    for surface in surfaces {
        scene.insert_primitive(surface);
    }
    scene.finish();
    renderer
        .render_scene_to_image(&scene, size(DevicePixels(width), DevicePixels(height)))
        .unwrap()
        .pixels()
        .map(|pixel| pixel.0)
        .collect()
}

/// The colours at `points` of a `width` by `height` image of `surfaces`.
fn colours_at<const N: usize>(
    renderer: &mut dyn PlatformHeadlessRenderer,
    surfaces: impl IntoIterator<Item = PaintSurface>,
    image_size: (i32, i32),
    points: [(u32, u32); N],
) -> [[u8; 4]; N] {
    let width = u32::try_from(image_size.0).unwrap();
    let pixels = pixels_of(renderer, surfaces, image_size);
    points.map(|(x, y)| pixels[usize::try_from(y.strict_mul(width).strict_add(x)).unwrap()])
}

/// Whether `drawn` is `bar`'s colour, opaque.
fn is(drawn: [u8; 4], bar: Bar) -> bool {
    let [red, green, blue, alpha] = drawn;
    alpha == 255
        && [red, green, blue]
            .into_iter()
            .zip(bar.rgb)
            .all(|(drawn, colour)| drawn.abs_diff(colour) <= TOLERANCE)
}

/// Asserts that `drawn` are the colours of `expected`, in order.
#[track_caller]
fn assert_bars<const N: usize>(renderer: &str, drawn: [[u8; 4]; N], expected: [Bar; N]) {
    let colours = expected.map(|bar| bar.rgb);
    assert!(
        drawn.into_iter().zip(expected).all(|(drawn, bar)| is(drawn, bar)),
        "{renderer} drew {drawn:?}, not {colours:?}"
    );
}

/// The middle of each bar of a whole 64 by 32 picture, left to right.
const ACROSS: [(u32, u32); 4] = [(8, 16), (24, 16), (40, 16), (56, 16)];
/// The middle of each quarter of a 32 by 64 image, top to bottom.
const DOWN: [(u32, u32); 4] = [(16, 8), (16, 24), (16, 40), (16, 56)];

/// The size of an image as wide as a picture of four bars.
const WIDE: (i32, i32) = (64, 32);
/// The size of an image for that picture on its side.
const TALL: (i32, i32) = (32, 64);
/// The size of an image half as wide as the picture.
const SQUARE: (i32, i32) = (32, 32);
/// The size of an image holding two pictures, one above the other.
const DOUBLE: (i32, i32) = (64, 64);

/// [`BARS`] in the opposite order.
fn reversed() -> [Bar; 4] {
    let mut bars = BARS;
    bars.reverse();
    bars
}

#[test]
fn a_frame_draws_its_colours_and_draws_them_again() {
    for (name, mut renderer) in renderers() {
        let frame = bars(&VideoStream::new());
        let whole = rect(0.0, 0.0, 64.0, 32.0);

        let first = colours_at(&mut *renderer, [surface(Arc::clone(&frame), whole)], WIDE, ACROSS);
        let again = colours_at(&mut *renderer, [surface(frame, whole)], WIDE, ACROSS);

        assert_bars(name, first, BARS);
        assert_bars(name, again, BARS);
    }
}

/// The next upright frame of `stream`, holding [`BARS`] as NV12.
fn nv12_bars(stream: &VideoStream, bars: [Bar; 4]) -> Arc<VideoFrame> {
    stream
        .nv12_frame(
            Arc::new(bars_of(bars, 16, 32).interleaved()),
            YuvMatrix::Bt709,
            YuvRange::Limited,
            VideoRotation::None,
        )
        .unwrap()
}

#[test]
fn an_nv12_frame_draws_the_same_pixels_as_its_i420() {
    for (name, mut renderer) in renderers() {
        let whole = rect(0.0, 0.0, 64.0, 32.0);
        let planar = pixels_of(&mut *renderer, [surface(bars(&VideoStream::new()), whole)], WIDE);

        let biplanar = pixels_of(
            &mut *renderer,
            [surface(nv12_bars(&VideoStream::new(), BARS), whole)],
            WIDE,
        );

        assert_bars(
            name,
            [biplanar[16 * 64 + 8], biplanar[16 * 64 + 56]],
            [BARS[0], BARS[3]],
        );
        for (drawn, wanted) in biplanar.iter().zip(&planar) {
            assert!(
                drawn
                    .iter()
                    .zip(wanted)
                    .all(|(channel, other)| channel.abs_diff(*other) <= 1),
                "{name} drew {drawn:?} from NV12 and {wanted:?} from I420"
            );
        }
    }
}

#[test]
fn a_stream_that_changes_layout_draws_the_new_frame() {
    for (name, mut renderer) in renderers() {
        let stream = VideoStream::new();
        let whole = rect(0.0, 0.0, 64.0, 32.0);
        let planar = colours_at(&mut *renderer, [surface(bars(&stream), whole)], WIDE, ACROSS);

        let biplanar = colours_at(
            &mut *renderer,
            [surface(nv12_bars(&stream, reversed()), whole)],
            WIDE,
            ACROSS,
        );
        let planar_again = colours_at(&mut *renderer, [surface(bars(&stream), whole)], WIDE, ACROSS);

        assert_bars(name, planar, BARS);
        assert_bars(name, biplanar, reversed());
        assert_bars(name, planar_again, BARS);
    }
}

#[test]
fn a_frame_of_an_odd_height_draws_its_colours() {
    for (name, mut renderer) in renderers() {
        let frame = VideoStream::new()
            .frame(
                Arc::new(bars_of(BARS, 16, 33)),
                YuvMatrix::Bt709,
                YuvRange::Limited,
                VideoRotation::None,
            )
            .unwrap();

        let drawn = colours_at(
            &mut *renderer,
            [surface(frame, rect(0.0, 0.0, 64.0, 32.0))],
            WIDE,
            ACROSS,
        );

        assert_bars(name, drawn, BARS);
    }
}

#[test]
fn a_mirrored_frame_draws_flipped() {
    for (name, mut renderer) in renderers() {
        let mirrored = PaintSurface {
            mirrored: true,
            ..surface(bars(&VideoStream::new()), rect(0.0, 0.0, 64.0, 32.0))
        };

        let drawn = colours_at(&mut *renderer, [mirrored], WIDE, ACROSS);

        assert_bars(name, drawn, reversed());
    }
}

#[test]
fn a_frame_on_its_side_draws_upright() {
    for (name, mut renderer) in renderers() {
        let stream = VideoStream::new();
        let tall = rect(0.0, 0.0, 32.0, 64.0);

        // A quarter turn clockwise brings the picture's left edge to the top.
        let quarter = surface(frame_of(&stream, BARS, VideoRotation::Quarter), tall);
        assert_bars(name, colours_at(&mut *renderer, [quarter], TALL, DOWN), BARS);

        let three_quarters = surface(frame_of(&stream, BARS, VideoRotation::ThreeQuarters), tall);
        assert_bars(
            name,
            colours_at(&mut *renderer, [three_quarters], TALL, DOWN),
            reversed(),
        );

        let half = surface(frame_of(&stream, BARS, VideoRotation::Half), rect(0.0, 0.0, 64.0, 32.0));
        assert_bars(name, colours_at(&mut *renderer, [half], WIDE, ACROSS), reversed());
    }
}

#[test]
fn a_mirrored_frame_on_its_side_flips_left_to_right() {
    for (name, mut renderer) in renderers() {
        let stream = VideoStream::new();
        let turned = PaintSurface {
            mirrored: true,
            ..surface(
                frame_of(&stream, BARS, VideoRotation::Quarter),
                rect(0.0, 0.0, 32.0, 64.0),
            )
        };

        // The bars lie one above another, so flipping left to right keeps their order.
        assert_bars(name, colours_at(&mut *renderer, [turned], TALL, DOWN), BARS);
    }
}

#[test]
fn rounded_corners_cut_the_picture() {
    for (name, mut renderer) in renderers() {
        let corner_and_middle = [(0, 0), (8, 16)];
        let [bare, _] = colours_at(&mut *renderer, [], WIDE, corner_and_middle);
        let rounded = PaintSurface {
            corner_radii: Corners::all(ScaledPixels(12.0)),
            ..surface(bars(&VideoStream::new()), rect(0.0, 0.0, 64.0, 32.0))
        };

        let [corner, middle] = colours_at(&mut *renderer, [rounded], WIDE, corner_and_middle);

        assert_eq!(corner, bare, "{name} drew over the corner");
        assert_bars(name, [middle], [BARS[0]]);
    }
}

#[test]
fn a_picture_larger_than_its_bounds_shows_what_is_inside_them() {
    for (name, mut renderer) in renderers() {
        let bounds = rect(0.0, 0.0, 32.0, 32.0);
        let covering = PaintSurface {
            picture_bounds: rect(-16.0, 0.0, 64.0, 32.0),
            ..surface(bars(&VideoStream::new()), bounds)
        };

        let drawn = colours_at(&mut *renderer, [covering], SQUARE, [(8, 16), (24, 16)]);

        assert_bars(name, drawn, [BARS[1], BARS[2]]);
    }
}

#[test]
fn a_newer_frame_replaces_the_picture() {
    for (name, mut renderer) in renderers() {
        let stream = VideoStream::new();
        let whole = rect(0.0, 0.0, 64.0, 32.0);
        let first = colours_at(&mut *renderer, [surface(bars(&stream), whole)], WIDE, ACROSS);

        let newer = frame_of(&stream, reversed(), VideoRotation::None);
        let second = colours_at(&mut *renderer, [surface(newer, whole)], WIDE, ACROSS);
        let larger = stream
            .frame(
                Arc::new(bars_of(BARS, 32, 64)),
                YuvMatrix::Bt709,
                YuvRange::Limited,
                VideoRotation::None,
            )
            .unwrap();
        let third = colours_at(&mut *renderer, [surface(larger, whole)], WIDE, ACROSS);

        assert_bars(name, first, BARS);
        assert_bars(name, second, reversed());
        assert_bars(name, third, BARS);
    }
}

#[test]
fn two_streams_draw_their_own_pictures() {
    for (name, mut renderer) in renderers() {
        let above = surface(bars(&VideoStream::new()), rect(0.0, 0.0, 64.0, 32.0));
        let below = surface(
            frame_of(&VideoStream::new(), reversed(), VideoRotation::None),
            rect(0.0, 32.0, 64.0, 32.0),
        );

        let drawn = colours_at(
            &mut *renderer,
            [above, below],
            DOUBLE,
            [(8, 16), (56, 16), (8, 48), (56, 48)],
        );

        assert_bars(name, drawn, [BARS[0], BARS[3], BARS[3], BARS[0]]);
    }
}
