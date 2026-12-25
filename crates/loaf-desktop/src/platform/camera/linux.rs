//! The machine's cameras and their capture through `Video4Linux`, by the
//! `v4l` crate. A camera is asked for YUYV, which is converted once into
//! the I420 that is both sent and drawn.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};

use gpui::{I420Planes, SurfaceSource, VideoStream, YuvMatrix, YuvRange};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::video_frame::{I420Buffer, VideoBuffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{Camera, CameraChoice, CameraId, Cameras};
use loaf_core::ports::media_engine::MediaError;
use v4l::buffer::Type;
use v4l::capability::Flags;
use v4l::context::{self, Node as DeviceNode};
use v4l::io::mmap::Stream;
use v4l::io::traits::CaptureStream as _;
use v4l::video::Capture as _;
use v4l::video::capture::Parameters;
use v4l::{Device, Format, FourCC};

use super::Captured;

/// The width a camera is asked for.
const WIDTH: u32 = 1280;
/// The height a camera is asked for.
const HEIGHT: u32 = 720;
/// The frames a second a camera is asked for.
const FRAMES_A_SECOND: u32 = 30;
/// The packed 4:2:2 format a camera is asked for.
const YUYV: [u8; 4] = *b"YUYV";
/// How many of the driver's buffers the capture maps.
const BUFFERS: u32 = 4;
/// How long the capture waits for a frame before it looks whether it was
/// stopped.
const FRAME_WAIT: Duration = Duration::from_millis(200);
/// The error number of a device another program holds (`EBUSY`).
const BUSY: i32 = 16;
/// The error number of a device that is gone (`ENODEV`).
const GONE: i32 = 19;

/// A `Video4Linux` node that captures video.
struct Node {
    /// The camera's name.
    name: String,
    /// The node's path, such as `/dev/video0`.
    path: PathBuf,
}

/// The nodes that capture video, lowest numbered first. A camera's second
/// node, which carries only metadata, isn't one.
fn capture_nodes() -> Vec<Node> {
    let mut nodes = context::enum_devices();
    nodes.sort_by_key(DeviceNode::index);
    nodes
        .into_iter()
        .filter_map(|node| {
            let capabilities = Device::with_path(node.path()).ok()?.query_caps().ok()?;
            capabilities.capabilities.contains(Flags::VIDEO_CAPTURE).then(|| Node {
                name: node.name().unwrap_or(capabilities.card),
                path: node.path().to_owned(),
            })
        })
        .collect()
}

/// `nodes` as the core lists them, each known by its name; the first is
/// the default, since Linux names none.
fn cameras_of(nodes: &[Node]) -> Cameras {
    Cameras {
        cameras: nodes
            .iter()
            .map(|node| Camera {
                id: CameraId::from(node.name.clone()),
                name: node.name.clone(),
            })
            .collect(),
        default: nodes.first().map(|node| node.name.clone()),
    }
}

/// The machine's cameras as they are now, each known by its name.
#[must_use]
pub fn list() -> Cameras {
    cameras_of(&capture_nodes())
}

/// A frame's I420 pixels, shared by what sends them and what draws them.
#[derive(Clone)]
struct Pixels(Arc<I420Buffer>);

impl AsRef<dyn VideoBuffer> for Pixels {
    fn as_ref(&self) -> &(dyn VideoBuffer + 'static) {
        &*self.0
    }
}

impl I420Planes for Pixels {
    fn width(&self) -> u32 {
        self.0.width()
    }

    fn height(&self) -> u32 {
        self.0.height()
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        let (luma, blue, red) = self.0.data();
        let (luma_stride, blue_stride, red_stride) = self.0.strides();
        match index {
            0 => (luma, luma_stride),
            1 => (blue, blue_stride),
            _ => (red, red_stride),
        }
    }
}

/// The I420 picture of `yuyv`, a frame `width` by `height` whose rows are
/// `stride` bytes apart; `None` when `yuyv` is shorter than such a frame,
/// as a frame the driver cut short is.
fn convert(yuyv: &[u8], width: u32, height: u32, stride: u32) -> Option<I420Buffer> {
    let row = usize::try_from(width.div_ceil(2).checked_mul(4)?).ok()?;
    let rows_before_last = usize::try_from(height.checked_sub(1)?).ok()?;
    let needed = usize::try_from(stride)
        .ok()?
        .checked_mul(rows_before_last)?
        .checked_add(row)?;
    if width == 0 || usize::try_from(stride).ok()? < row || yuyv.len() < needed {
        return None;
    }
    let mut picture = I420Buffer::new(width, height);
    let (luma_stride, blue_stride, red_stride) = picture.strides();
    let (luma, blue, red) = picture.data_mut();
    yuv_helper::yuy2_to_i420(
        yuyv,
        stride,
        luma,
        luma_stride,
        blue,
        blue_stride,
        red,
        red_stride,
        i32::try_from(width).ok()?,
        i32::try_from(height).ok()?,
    );
    Some(picture)
}

/// One frame a camera took.
pub struct CameraFrame {
    /// Its pixels.
    pixels: Pixels,
    /// The stream of frames it is one of, as GPUI draws them.
    stream: Arc<VideoStream>,
}

impl CameraFrame {
    /// Hands the frame to `source` to encode and send; the frame's pixels
    /// are shared with it.
    pub fn send_to(&self, source: &NativeVideoSource) {
        source.capture_frame(&VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            // The source stamps it with the time it arrives.
            timestamp_us: 0,
            frame_metadata: None,
            buffer: self.pixels.clone(),
        });
    }

    /// The frame as GPUI draws it, its pixels shared with it; `None` for a
    /// frame GPUI can't draw.
    #[must_use]
    pub fn drawn(&self) -> Option<SurfaceSource> {
        self.stream
            .frame(
                Arc::new(self.pixels.clone()),
                YuvMatrix::default(),
                YuvRange::default(),
                gpui::VideoRotation::None,
            )
            .ok()
            .map(SurfaceSource::from)
    }
}

/// A camera being captured. Dropping it stops the camera.
pub struct Capture {
    /// Tells the capturing thread to stop.
    stopped: Arc<AtomicBool>,
    /// The thread that reads the camera's frames.
    reader: Option<JoinHandle<()>>,
}

impl Capture {
    /// Starts capturing the camera `choice` stands for at 1280 by 720, or
    /// the nearest size it gives: the chosen one when the machine has it,
    /// the first otherwise. `on_event` gets each frame and, once, why the
    /// camera stopped.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoCamera`] when the machine has no camera;
    /// [`MediaError::CameraFailed`] when the camera can't be opened or
    /// gives no YUYV.
    pub fn start(
        choice: &CameraChoice,
        on_event: impl Fn(Captured) + Send + Sync + 'static,
    ) -> Result<Self, MediaError> {
        let nodes = capture_nodes();
        let node = cameras_of(&nodes)
            .chosen(choice)
            .and_then(|chosen| nodes.iter().find(|node| node.name == chosen.name))
            .ok_or(MediaError::NoCamera)?;
        let name = node.name.clone();
        let failed = |error: io::Error| camera_error(&name, &error);

        let device = Device::with_path(&node.path).map_err(failed)?;
        let format = device
            .set_format(&Format::new(WIDTH, HEIGHT, FourCC::new(&YUYV)))
            .map_err(failed)?;
        if format.fourcc.repr != YUYV {
            return Err(MediaError::CameraFailed {
                message: format!("{name} gives no YUYV picture (it gives {}).", format.fourcc),
            });
        }
        // A camera that can't change its rate keeps its own.
        if let Err(error) = device.set_params(&Parameters::with_fps(FRAMES_A_SECOND)) {
            tracing::debug!(%error, "the camera keeps its own frame rate");
        }
        let mut frames = Stream::with_buffers(&device, Type::VideoCapture, BUFFERS).map_err(failed)?;
        frames.set_timeout(FRAME_WAIT);

        let stopped = Arc::new(AtomicBool::new(false));
        let (is_stopped, stream) = (Arc::clone(&stopped), Arc::new(VideoStream::new()));
        let reader = thread::Builder::new()
            .name("camera".to_owned())
            .spawn(move || {
                // Held so that the node stays open while its frames are read.
                let _device = device;
                while !is_stopped.load(Ordering::Relaxed) {
                    match frames.next() {
                        Ok((yuyv, _)) => {
                            if let Some(picture) = convert(yuyv, format.width, format.height, format.stride) {
                                on_event(Captured::Frame(CameraFrame {
                                    pixels: Pixels(Arc::new(picture)),
                                    stream: Arc::clone(&stream),
                                }));
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::TimedOut => {}
                        Err(error) => {
                            on_event(Captured::Stopped(camera_error(&name, &error)));
                            return;
                        }
                    }
                }
            })
            .map_err(|error| camera_error(&node.name, &error))?;
        Ok(Self {
            stopped,
            reader: Some(reader),
        })
    }
}

impl Drop for Capture {
    /// Stops the camera and waits until its node is closed, so that it can
    /// be opened again at once: at most as long as one wait for a frame.
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(reader) = self.reader.take() {
            // A reader that panicked has closed the node too.
            drop(reader.join());
        }
    }
}

/// Why the camera `name` isn't captured, from the system's `error`.
fn camera_error(name: &str, error: &io::Error) -> MediaError {
    let message = match error.raw_os_error() {
        Some(BUSY) => format!("{name} is in use by another app."),
        Some(GONE) => format!("{name} was disconnected."),
        Some(_) | None => format!("{name} failed: {error}."),
    };
    MediaError::CameraFailed { message }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn yuyv_becomes_a_picture_of_its_size() {
        // Two rows of two pixels, each row padded to six bytes.
        let yuyv = [10, 100, 20, 200, 0, 0, 30, 110, 40, 210];

        let picture = convert(&yuyv, 2, 2, 6).unwrap();

        assert_eq!((picture.width(), picture.height()), (2, 2));
        let (luma, blue, red) = picture.data();
        let (luma_stride, _, _) = picture.strides();
        let second_row = usize::try_from(luma_stride).unwrap();
        assert_eq!(
            (luma.get(..2), luma.get(second_row..second_row.saturating_add(2))),
            (Some(&[10, 20][..]), Some(&[30, 40][..]))
        );
        assert_eq!((blue.first(), red.first()), (Some(&105), Some(&205)));
    }

    #[test]
    fn a_frame_cut_short_is_no_picture() {
        assert!(convert(&[0; 9], 2, 2, 6).is_none());
        assert!(convert(&[0; 16], 2, 2, 3).is_none(), "rows closer than their pixels");
        assert!(convert(&[], 0, 0, 0).is_none());
    }

    #[test]
    fn a_camera_that_cant_be_captured_is_named() {
        let failed = |code: i32, message: &str| {
            assert_eq!(
                camera_error("Integrated Camera", &io::Error::from_raw_os_error(code)),
                MediaError::CameraFailed {
                    message: message.to_owned()
                }
            );
        };

        failed(BUSY, "Integrated Camera is in use by another app.");
        failed(GONE, "Integrated Camera was disconnected.");
        failed(13_i32, "Integrated Camera failed: Permission denied (os error 13).");
    }

    #[test]
    fn the_first_camera_is_the_default() {
        let node = |name: &str| Node {
            name: name.to_owned(),
            path: PathBuf::from("/dev/video0"),
        };

        let cameras = cameras_of(&[node("Integrated Camera"), node("HD Webcam")]);

        assert_eq!(
            cameras
                .chosen(&CameraChoice::SystemDefault)
                .map(|camera| camera.name.as_str()),
            Some("Integrated Camera")
        );
        assert_eq!(cameras_of(&[]), Cameras::default());
    }
}
