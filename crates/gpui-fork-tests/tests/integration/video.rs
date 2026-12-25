//! The fork's video frames: a frame is checked when it is made, so a
//! renderer can't read past its planes, and the wgpu renderer's shaders
//! that draw frames are valid.

use alloc::sync::Arc;

use gpui::{
    DevicePixels, I420Planes, VideoFrame, VideoFrameError, VideoRotation, VideoStream, YuvMatrix, YuvRange, size,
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

/// A black `width` by `height` frame whose rows carry `pad` unused bytes.
fn owned(width: u32, height: u32, pad: u32) -> Owned {
    let plane = |plane_width: u32, plane_height: u32| {
        let stride = plane_width.strict_add(pad);
        (
            vec![0; usize::try_from(stride.strict_mul(plane_height)).unwrap()],
            stride,
        )
    };
    let (chroma_width, chroma_height) = (width.midpoint(0), height.midpoint(0));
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

#[test]
fn a_frame_a_renderer_would_read_past_is_refused() {
    let stream = VideoStream::new();

    assert_eq!(
        frame(&stream, owned(63, 32, 0)).unwrap_err(),
        VideoFrameError::BadDimensions { width: 63, height: 32 }
    );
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

/// The two sources the wgpu renderer compiles: the shared shaders followed
/// by each way of passing instances.
const WGPU_SHADERS: [(&str, &str); 2] = [
    (
        "storage buffers",
        concat!(
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders.wgsl"),
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders_storage.wgsl"),
        ),
    ),
    (
        "WebGL",
        concat!(
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders.wgsl"),
            include_str!("../../../../vendor/gpui-pre-wgpu/src/shaders_webgl.wgsl"),
        ),
    ),
];

#[test]
fn the_wgpu_shaders_that_draw_a_frame_are_valid() {
    for (name, source) in WGPU_SHADERS {
        let module = wgsl::parse_str(source).unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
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
