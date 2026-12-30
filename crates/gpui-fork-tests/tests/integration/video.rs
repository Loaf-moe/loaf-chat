//! The fork's video frames: a frame is checked when it is made, so a
//! renderer can't read past its planes, and the wgpu renderer's shaders
//! that draw frames are valid.

use alloc::sync::Arc;

use gpui::{
    DevicePixels, I420Planes, IntoElement as _, Nv12Planes, ObjectFit, Styled as _, TestAppContext, VideoFrame,
    VideoFrameError, VideoRotation, VideoStream, YuvMatrix, YuvRange, point, px, size, surface,
};
use naga::front::wgsl;
use naga::valid::{Capabilities, ValidationFlags, Validator};

/// A frame's pixels held in vectors.
pub(super) struct Owned {
    /// The luma plane's width.
    width: u32,
    /// The luma plane's height.
    height: u32,
    /// Y, U and V: each plane's bytes and its stride.
    planes: [(Vec<u8>, u32); 3],
}

impl Owned {
    /// A `width` by `height` frame of `planes`: Y, U and V, each its bytes and stride.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "the render tests build frames with it, and they run on macOS")
    )]
    pub(super) const fn new(width: u32, height: u32, planes: [(Vec<u8>, u32); 3]) -> Self {
        Self { width, height, planes }
    }
}

impl I420Planes for Owned {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        let (data, stride) = &self.planes[index];
        (data, *stride)
    }
}

impl Owned {
    /// The same picture as NV12: its U and V rows interleaved into one plane.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "the render tests draw it, and they run on macOS")
    )]
    pub(super) fn interleaved(&self) -> OwnedNv12 {
        let [luma, (blue, blue_stride), (red, red_stride)] = &self.planes;
        let chroma_width = usize::try_from(self.width.div_ceil(2)).unwrap();
        let rows = blue
            .chunks(usize::try_from(*blue_stride).unwrap())
            .zip(red.chunks(usize::try_from(*red_stride).unwrap()));
        let chroma = rows
            .flat_map(|(blue_row, red_row)| {
                blue_row[..chroma_width]
                    .iter()
                    .zip(&red_row[..chroma_width])
                    .flat_map(|(blue_sample, red_sample)| [*blue_sample, *red_sample])
            })
            .collect();
        OwnedNv12 {
            width: self.width,
            height: self.height,
            planes: [luma.clone(), (chroma, self.width.div_ceil(2).strict_mul(2))],
        }
    }
}

/// An NV12 frame that owns its pixels.
pub(super) struct OwnedNv12 {
    /// The width of the luma plane.
    width: u32,
    /// The height of the luma plane.
    height: u32,
    /// Y, then Cb and Cr interleaved: each plane's bytes and its stride.
    planes: [(Vec<u8>, u32); 2],
}

impl Nv12Planes for OwnedNv12 {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        let (data, stride) = &self.planes[index];
        (data, *stride)
    }
}

/// A black `width` by `height` NV12 frame whose chroma plane has
/// `chroma_stride` bytes to a row and `chroma_rows` rows.
fn nv12(width: u32, height: u32, chroma_stride: u32, chroma_rows: u32) -> OwnedNv12 {
    let bytes = |stride: u32, rows: u32| vec![0; usize::try_from(stride.strict_mul(rows)).unwrap()];
    OwnedNv12 {
        width,
        height,
        planes: [
            (bytes(width, height), width),
            (bytes(chroma_stride, chroma_rows), chroma_stride),
        ],
    }
}

/// The next frame of `stream`, holding the NV12 `planes`, upright.
fn nv12_frame(stream: &VideoStream, planes: OwnedNv12) -> Result<Arc<VideoFrame>, VideoFrameError> {
    stream.nv12_frame(
        Arc::new(planes),
        YuvMatrix::Bt709,
        YuvRange::Limited,
        VideoRotation::None,
    )
}

#[test]
fn an_nv12_frame_takes_a_chroma_plane_as_wide_as_the_picture() {
    let stream = VideoStream::new();

    let even = nv12_frame(&stream, nv12(64, 32, 64, 16)).unwrap();
    // An odd picture's last chroma pair still takes two bytes, and its last row a whole row.
    let odd = nv12_frame(&stream, nv12(63, 31, 64, 16)).unwrap();

    assert_eq!((even.width(), even.height()), (64, 32));
    assert_eq!((odd.width(), odd.height()), (63, 31));
    assert_eq!(odd.generation(), 2);
}

#[test]
fn an_nv12_frame_whose_chroma_is_too_small_is_refused() {
    let stream = VideoStream::new();

    let narrow = nv12_frame(&stream, nv12(64, 32, 32, 16)).unwrap_err();
    let short = nv12_frame(&stream, nv12(64, 32, 64, 15)).unwrap_err();
    let odd = nv12_frame(&stream, nv12(63, 31, 63, 16)).unwrap_err();
    let empty = nv12_frame(&stream, nv12(0, 32, 64, 16)).unwrap_err();

    assert_eq!(narrow, VideoFrameError::BadPlane { index: 1 });
    assert_eq!(short, VideoFrameError::BadPlane { index: 1 });
    assert_eq!(odd, VideoFrameError::BadPlane { index: 1 });
    assert_eq!(empty, VideoFrameError::BadDimensions { width: 0, height: 32 });
}

/// A black `width` by `height` frame whose rows carry `pad` unused bytes.
fn owned(width: u32, height: u32, pad: u32) -> Owned {
    let plane = |plane_width: u32, plane_height: u32| {
        let stride = plane_width.strict_add(pad);
        (
            vec![0; usize::try_from(stride.strict_mul(plane_height)).unwrap()],
            stride,
        )
    };
    let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
    Owned {
        width,
        height,
        planes: [
            plane(width, height),
            plane(chroma_width, chroma_height),
            plane(chroma_width, chroma_height),
        ],
    }
}

/// The next frame of `stream`, holding `planes`, upright.
fn frame(stream: &VideoStream, planes: Owned) -> Result<Arc<VideoFrame>, VideoFrameError> {
    stream.frame(
        Arc::new(planes),
        YuvMatrix::Bt709,
        YuvRange::Limited,
        VideoRotation::None,
    )
}

#[test]
fn a_frame_takes_tight_and_padded_planes() {
    let stream = VideoStream::new();

    let tight = frame(&stream, owned(64, 32, 0)).unwrap();
    let padded = frame(&stream, owned(64, 32, 16)).unwrap();

    assert_eq!((tight.generation(), padded.generation()), (1, 2));
    assert_eq!(tight.stream(), padded.stream());
    assert_ne!(VideoStream::new().id(), stream.id());
}

#[test]
fn a_stream_takes_frames_of_another_size() {
    let stream = VideoStream::new();

    let wide = frame(&stream, owned(64, 32, 0)).unwrap();
    let tall = frame(&stream, owned(32, 64, 0)).unwrap();

    assert_eq!((wide.width(), wide.height()), (64, 32));
    assert_eq!((tall.width(), tall.height()), (32, 64));
    assert!(tall.generation() > wide.generation());
    assert_eq!(wide.stream(), tall.stream());
}

#[test]
fn a_size_on_its_side_is_turned_upright() {
    let wide = size(DevicePixels(64), DevicePixels(32));
    let tall = size(DevicePixels(32), DevicePixels(64));

    assert_eq!(VideoRotation::None.upright(wide), wide);
    assert_eq!(VideoRotation::Quarter.upright(wide), tall);
    assert_eq!(VideoRotation::Half.upright(wide), wide);
    assert_eq!(VideoRotation::ThreeQuarters.upright(wide), tall);
}

#[test]
fn a_frame_on_its_side_is_laid_out_turned() {
    let stream = VideoStream::new();
    let turned = |rotation| {
        stream
            .frame(
                Arc::new(owned(64, 32, 0)),
                YuvMatrix::Bt709,
                YuvRange::Limited,
                rotation,
            )
            .unwrap()
            .display_size()
    };

    let wide = size(DevicePixels(64), DevicePixels(32));
    let tall = size(DevicePixels(32), DevicePixels(64));
    assert_eq!(turned(VideoRotation::None), wide);
    assert_eq!(turned(VideoRotation::Quarter), tall);
    assert_eq!(turned(VideoRotation::Half), wide);
    assert_eq!(turned(VideoRotation::ThreeQuarters), tall);
}

#[gpui::test]
fn a_surfaces_corner_radii_are_clamped_to_its_bounds(cx: &mut TestAppContext) {
    let frame = frame(&VideoStream::new(), owned(4, 2, 0)).unwrap();
    let window = cx.add_empty_window();
    window.draw(point(px(0.0), px(0.0)), size(px(100.0), px(100.0)), |_, _| {
        surface(frame)
            .size_full()
            .rounded(px(100.0))
            .object_fit(ObjectFit::Cover)
            .into_any_element()
    });

    let (radius, half) = window.update(|window, _| {
        (
            window
                .painted_surfaces()
                .last()
                .map(|surface| surface.corner_radii.top_left),
            px(50.0).scale(window.scale_factor()),
        )
    });

    assert_eq!(radius, Some(half));
}

#[test]
fn a_frame_of_an_odd_size_is_a_frame() {
    let stream = VideoStream::new();

    let odd = frame(&stream, owned(63, 33, 4)).unwrap();

    assert_eq!((odd.width(), odd.height()), (63, 33));
}

#[test]
fn a_frame_a_renderer_would_read_past_is_refused() {
    let stream = VideoStream::new();

    let mut odd = owned(63, 33, 0);
    // An odd frame's last column and row have chroma of their own.
    odd.planes[1] = (vec![0; 31 * 16], 31);
    assert_eq!(frame(&stream, odd).unwrap_err(), VideoFrameError::BadPlane { index: 1 });
    assert_eq!(
        frame(&stream, owned(0, 0, 0)).unwrap_err(),
        VideoFrameError::BadDimensions { width: 0, height: 0 }
    );

    let mut short = owned(64, 32, 0);
    short.planes[2].0.pop();
    assert_eq!(
        frame(&stream, short).unwrap_err(),
        VideoFrameError::BadPlane { index: 2 }
    );

    let mut narrow = owned(64, 32, 0);
    narrow.planes[0].1 = 63;
    assert_eq!(
        frame(&stream, narrow).unwrap_err(),
        VideoFrameError::BadPlane { index: 0 }
    );
}

/// The sources the wgpu renderer compiles: the shared shaders followed by
/// each way of passing instances, and the subpixel text variant with the
/// capability it needs.
const WGPU_SHADERS: [(&str, &str, Capabilities); 3] = [
    (
        "storage buffers",
        concat!(
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders.wgsl"),
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders_storage.wgsl"),
        ),
        Capabilities::empty(),
    ),
    (
        "WebGL",
        concat!(
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders.wgsl"),
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders_webgl.wgsl"),
        ),
        Capabilities::empty(),
    ),
    (
        "subpixel text",
        concat!(
            "enable dual_source_blending;\n",
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders.wgsl"),
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders_storage.wgsl"),
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders_subpixel.wgsl"),
        ),
        Capabilities::DUAL_SOURCE_BLENDING,
    ),
];

#[test]
fn the_wgpu_shaders_that_draw_a_frame_are_valid() {
    for (name, source, capabilities) in WGPU_SHADERS {
        let module = wgsl::parse_str(source).unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
        Validator::new(ValidationFlags::all(), capabilities)
            .validate(&module)
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));

        let surface = module
            .global_variables
            .iter()
            .filter(|(_, variable)| {
                variable
                    .name
                    .as_deref()
                    .is_some_and(|name| ["t_y", "t_u", "t_v"].contains(&name))
            })
            .count();
        assert_eq!(surface, 3, "{name}: a frame's three planes are bound");
    }
}
