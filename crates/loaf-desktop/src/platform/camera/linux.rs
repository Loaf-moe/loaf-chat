//! The machine's cameras and their capture through `Video4Linux`, by the
//! `v4l` crate. A camera is asked for YUYV, or UYVY when it gives no YUYV,
//! which is converted once into the NV12 that is both encoded and drawn.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};

use gpui::{SurfaceSource, VideoRotation, VideoStream, YuvMatrix, YuvRange};
use livekit::webrtc::native::yuv_helper::{uyvy_to_nv12, yuy2_to_nv12};
use loaf_codecs::{CapturedPicture, Nv12Picture, Size};
use loaf_core::calls::{Camera, CameraChoice, CameraError, CameraId, CameraStep, Cameras};
use v4l::buffer::{Flags as BufferFlags, Type};
use v4l::capability::Flags;
use v4l::context::{self, Node as DeviceNode};
use v4l::io::mmap::Stream;
use v4l::io::traits::CaptureStream as _;
use v4l::video::Capture as _;
use v4l::video::capture::Parameters;
use v4l::{Device, Format, FourCC};

use super::{CAPTURE_HEIGHT, CAPTURE_WIDTH, Captured};
use crate::platform::pixels::Nv12Pixels;

/// The frames a second a camera is asked for.
const FRAMES_A_SECOND: u32 = 30;
/// The packed 4:2:2 format a camera is asked for: Y0 U Y1 V for each two
/// pixels.
const YUYV: [u8; 4] = *b"YUYV";
/// The packed 4:2:2 format a camera that gives no YUYV is asked for: U Y0
/// V Y1 for each two pixels.
const UYVY: [u8; 4] = *b"UYVY";
/// How many of the driver's buffers the capture maps.
const BUFFERS: u32 = 4;
/// How long the capture waits for a frame before it looks whether it was
/// stopped: stopping a camera takes at most this long.
const FRAME_WAIT: Duration = Duration::from_millis(50);

/// A `Video4Linux` node that captures video.
struct Node {
    /// The camera's name.
    name: String,
    /// The node's path, such as `/dev/video0`.
    path: PathBuf,
}

/// The machine's `Video4Linux` nodes that capture video.
struct Nodes {
    /// The nodes that can be opened, lowest numbered first. A camera's
    /// second node, which carries only metadata, isn't one.
    cameras: Vec<Node>,
    /// The first node the system doesn't let this account open.
    denied: Option<PathBuf>,
}

impl Nodes {
    /// The nodes as they are now.
    fn read() -> Self {
        let mut nodes = context::enum_devices();
        nodes.sort_by_key(DeviceNode::index);
        let mut read = Self {
            cameras: Vec::new(),
            denied: None,
        };
        for node in nodes {
            match Device::with_path(node.path()).and_then(|device| device.query_caps()) {
                Ok(capabilities) if capabilities.capabilities.contains(Flags::VIDEO_CAPTURE) => {
                    read.cameras.push(Node {
                        name: node.name().unwrap_or(capabilities.card),
                        path: node.path().to_owned(),
                    });
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    read.denied.get_or_insert_with(|| node.path().to_owned());
                }
                Err(error) => tracing::debug!(%error, path = %node.path().display(), "a video node can't be read"),
            }
        }
        read
    }

    /// The nodes as the core lists them, each known by its name; the
    /// first is the default, since Linux names none.
    fn listed(&self) -> Cameras {
        Cameras::new(
            self.cameras
                .iter()
                .map(|node| Camera::new(node.name.as_str(), node.name.as_str()))
                .collect(),
            self.cameras.first().map(|node| CameraId::from(node.name.as_str())),
        )
    }

    /// The node `choice` is captured from.
    ///
    /// # Errors
    ///
    /// [`CameraError::NotPermitted`] when the only cameras are ones the
    /// system doesn't let this account open; [`CameraError::NoCamera`]
    /// when the machine has none.
    fn chosen(&self, choice: &CameraChoice) -> Result<&Node, CameraError> {
        self.listed()
            .chosen_index(choice)
            .and_then(|index| self.cameras.get(index))
            .ok_or_else(|| {
                self.denied
                    .as_ref()
                    .map_or(CameraError::NoCamera, |path| CameraError::NotPermitted {
                        path: path.display().to_string(),
                    })
            })
    }
}

/// The machine's cameras as they are now, each known by its name.
#[must_use]
pub fn list() -> Cameras {
    Nodes::read().listed()
}

/// The order of the samples in a packed 4:2:2 frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Packing {
    /// Y0 U Y1 V.
    Yuyv,
    /// U Y0 V Y1.
    Uyvy,
}

impl Packing {
    /// The packing of frames in `fourcc`; `None` for any other format.
    fn of(fourcc: FourCC) -> Option<Self> {
        match fourcc.repr {
            YUYV => Some(Self::Yuyv),
            UYVY => Some(Self::Uyvy),
            _ => None,
        }
    }

    /// The format a camera that offers `offered` is asked for: YUYV when it
    /// offers it, else UYVY when it offers that. A camera that offers
    /// neither is asked for YUYV and settles on a format of its own.
    fn asked(offered: &[FourCC]) -> FourCC {
        let offers = |packing: &[u8; 4]| offered.iter().any(|fourcc| fourcc.repr == *packing);
        FourCC::new(if !offers(&YUYV) && offers(&UYVY) { &UYVY } else { &YUYV })
    }
}

/// How a camera lays out the packed 4:2:2 frames it gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    /// A frame's width in pixels.
    width: u32,
    /// A frame's height in pixels.
    height: u32,
    /// How many bytes apart a frame's rows are.
    stride: u32,
    /// How many bytes a whole frame takes.
    bytes: usize,
    /// The order of each frame's samples.
    packing: Packing,
}

impl Layout {
    /// A frame `width` by `height` whose rows are `stride` bytes apart, its
    /// samples in `packing`'s order; `None` for a size no frame has, or rows
    /// closer than their pixels.
    fn new(width: u32, height: u32, stride: u32, packing: Packing) -> Option<Self> {
        let row = usize::try_from(width.div_ceil(2).checked_mul(4)?).ok()?;
        let rows_before_last = usize::try_from(height.checked_sub(1)?).ok()?;
        let apart = usize::try_from(stride).ok()?;
        let bytes = apart.checked_mul(rows_before_last)?.checked_add(row)?;
        (width > 0 && apart >= row).then_some(Self {
            width,
            height,
            stride,
            bytes,
            packing,
        })
    }

    /// How the camera named `camera` lays out frames of `format`, which
    /// it settled on.
    ///
    /// # Errors
    ///
    /// [`CameraError::WrongFormat`] for a format that is neither YUYV nor
    /// UYVY, and [`CameraError::UnusableFrameSize`] for a size no frame has.
    fn of(format: &Format, camera: &str) -> Result<Self, CameraError> {
        let packing = Packing::of(format.fourcc).ok_or_else(|| CameraError::WrongFormat {
            camera: camera.to_owned(),
            format: format.fourcc.to_string(),
        })?;
        Self::new(format.width, format.height, format.stride, packing).ok_or_else(|| CameraError::UnusableFrameSize {
            camera: camera.to_owned(),
            width: format.width,
            height: format.height,
            stride: format.stride,
        })
    }

    /// The NV12 picture of `frame`, a frame of this layout; `None` when
    /// `frame` is shorter than a whole frame. libyuv converts it in one
    /// pass: each pair of rows gives one row of chroma, the mean of the
    /// two rows' samples. The picture's rows are packed in one piece of
    /// memory, as a GPU's encoder takes them.
    fn convert(self, frame: &[u8]) -> Option<Nv12Picture> {
        let size = Size::new(self.width, self.height)?;
        let luma_bytes = usize::try_from(u64::from(self.width).checked_mul(u64::from(self.height))?).ok()?;
        // A row of chroma holds one pair for every two pixels.
        let chroma_stride = self.width.div_ceil(2).checked_mul(2)?;
        let chroma_bytes =
            usize::try_from(u64::from(chroma_stride).checked_mul(u64::from(self.height.div_ceil(2)))?).ok()?;
        let mut packed = vec![0; luma_bytes.checked_add(chroma_bytes)?];
        let (luma, chroma) = packed.split_at_mut(luma_bytes);
        let to_nv12 = match self.packing {
            Packing::Yuyv => yuy2_to_nv12,
            Packing::Uyvy => uyvy_to_nv12,
        };
        to_nv12(
            frame.get(..self.bytes)?,
            self.stride,
            luma,
            self.width,
            chroma,
            chroma_stride,
            i32::try_from(self.width).ok()?,
            i32::try_from(self.height).ok()?,
        );
        Nv12Picture::from_packed(packed, size)
    }
}

/// One frame a camera took.
pub struct CameraFrame {
    /// Its pixels.
    picture: Nv12Picture,
    /// The stream of frames it is one of, as GPUI draws them.
    stream: Arc<VideoStream>,
}

impl CameraFrame {
    /// The frame's picture as an encoder takes it, its pixels shared.
    #[must_use]
    pub fn picture(&self) -> CapturedPicture {
        CapturedPicture::Nv12(self.picture.clone())
    }

    /// The frame as GPUI draws it, its pixels shared with it; `None` for a
    /// frame GPUI can't draw.
    #[must_use]
    pub fn surface(&self) -> Option<SurfaceSource> {
        let frame = self.stream.nv12_frame(
            Arc::new(Nv12Pixels::from(self.picture.clone())),
            YuvMatrix::default(),
            YuvRange::default(),
            VideoRotation::None,
        );
        frame.ok().map(SurfaceSource::from)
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
    /// [`CameraError::NoCamera`] when the machine has no camera, and
    /// otherwise why the camera couldn't be opened or gives neither YUYV nor
    /// UYVY.
    pub fn start(
        choice: &CameraChoice,
        on_event: impl Fn(Captured) + Send + Sync + 'static,
    ) -> Result<Self, CameraError> {
        let nodes = Nodes::read();
        let node = nodes.chosen(choice)?;
        let failed_to = |step: CameraStep| {
            move |error: io::Error| Failure {
                camera: &node.name,
                path: &node.path,
                step,
                error,
            }
        };

        let device = Device::with_path(&node.path).map_err(failed_to(CameraStep::Open))?;
        let offered = device.enum_formats().map_err(failed_to(CameraStep::Configure))?;
        let offered: Vec<FourCC> = offered.into_iter().map(|described| described.fourcc).collect();
        let format = device
            .set_format(&Format::new(CAPTURE_WIDTH, CAPTURE_HEIGHT, Packing::asked(&offered)))
            .map_err(failed_to(CameraStep::Configure))?;
        let layout = Layout::of(&format, &node.name)?;
        // A camera that can't change its rate keeps its own.
        if let Err(error) = device.set_params(&Parameters::with_fps(FRAMES_A_SECOND)) {
            tracing::debug!(%error, "the camera keeps its own frame rate");
        }
        let mut frames =
            Stream::with_buffers(&device, Type::VideoCapture, BUFFERS).map_err(failed_to(CameraStep::Configure))?;
        frames.set_timeout(FRAME_WAIT);

        let stopped = Arc::new(AtomicBool::new(false));
        let (is_stopped, stream) = (Arc::clone(&stopped), Arc::new(VideoStream::new()));
        let (name, path) = (node.name.clone(), node.path.clone());
        let reader = thread::Builder::new()
            .name("camera".to_owned())
            .spawn(move || {
                // Held so that the node stays open while its frames are read.
                let _device = device;
                while !is_stopped.load(Ordering::Relaxed) {
                    let stop = match frames.next() {
                        // A frame the driver marks as damaged is skipped.
                        Ok((_, about)) if about.flags.contains(BufferFlags::ERROR) => None,
                        Ok((frame, _)) => match layout.convert(frame) {
                            Some(picture) => {
                                on_event(Captured::Frame(CameraFrame {
                                    picture,
                                    stream: Arc::clone(&stream),
                                }));
                                None
                            }
                            None => Some(CameraError::ShortFrame {
                                camera: name.clone(),
                                bytes: frame.len(),
                                whole: layout.bytes,
                            }),
                        },
                        Err(error) => Failure {
                            camera: &name,
                            path: &path,
                            step: CameraStep::Capture,
                            error,
                        }
                        .while_reading(),
                    };
                    if let Some(why) = stop {
                        on_event(Captured::Stopped(why));
                        return;
                    }
                }
            })
            .map_err(|error| CameraError::ThreadNotStarted {
                camera: node.name.clone(),
                text: error.to_string(),
            })?;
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

/// A camera the system failed.
struct Failure<'node> {
    /// The camera's name.
    camera: &'node str,
    /// The node's path.
    path: &'node Path,
    /// What the camera was being asked to do.
    step: CameraStep,
    /// The system's error.
    error: io::Error,
}

impl Failure<'_> {
    /// Why the capture stops after this failure to read a frame; `None`
    /// for a wait that ran out, after which the next frame is waited for.
    fn while_reading(self) -> Option<CameraError> {
        (self.error.kind() != io::ErrorKind::TimedOut).then(|| self.into())
    }
}

impl From<Failure<'_>> for CameraError {
    /// Why the camera isn't captured, as the core names it. A node that
    /// is gone when it is opened was disconnected since it was listed.
    fn from(failure: Failure<'_>) -> Self {
        let camera = failure.camera.to_owned();
        let number = failure.error.raw_os_error();
        let kind = failure.error.kind();
        if kind == io::ErrorKind::PermissionDenied {
            Self::NotPermitted {
                path: failure.path.display().to_string(),
            }
        } else if kind == io::ErrorKind::ResourceBusy {
            Self::InUse { camera }
        } else if kind == io::ErrorKind::NotFound || number == Some(libc::ENODEV) {
            Self::Disconnected { camera }
        } else {
            let code = number.map_or_else(|| kind.to_string(), |number| format!("os error {number}"));
            let whole = failure.error.to_string();
            // The system's text ends in its code.
            let text = whole.strip_suffix(&format!(" ({code})")).unwrap_or(&whole).to_owned();
            Self::Failed {
                camera,
                step: failure.step,
                code,
                text,
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The integrated camera's node.
    const NODE: &str = "/dev/video0";

    /// Why the integrated camera isn't captured after the system's error
    /// numbered `code` at `step`.
    fn failed(step: CameraStep, code: i32) -> CameraError {
        Failure {
            camera: "Integrated Camera",
            path: Path::new(NODE),
            step,
            error: io::Error::from_raw_os_error(code),
        }
        .into()
    }

    /// The node of the camera named `name`.
    fn node(name: &str) -> Node {
        Node {
            name: name.to_owned(),
            path: PathBuf::from(NODE),
        }
    }

    #[test]
    fn yuyv_becomes_nv12_of_its_size() {
        // Two rows of two pixels, each row padded to six bytes.
        let yuyv = [10, 100, 20, 200, 0, 0, 30, 110, 40, 210];

        let picture = Layout::new(2, 2, 6, Packing::Yuyv).unwrap().convert(&yuyv).unwrap();

        assert_eq!((picture.size().width(), picture.size().height()), (2, 2));
        assert_eq!(picture.luma().bytes(), [10, 20, 30, 40]);
        assert_eq!(picture.chroma().bytes(), [105, 205]);
    }

    #[test]
    fn uyvy_becomes_nv12_of_its_size() {
        // The pixels of the YUYV case, U Y0 V Y1, each row padded to six bytes.
        let uyvy = [100, 10, 200, 20, 0, 0, 110, 30, 210, 40];

        let picture = Layout::new(2, 2, 6, Packing::Uyvy).unwrap().convert(&uyvy).unwrap();

        assert_eq!((picture.size().width(), picture.size().height()), (2, 2));
        assert_eq!(picture.luma().bytes(), [10, 20, 30, 40]);
        assert_eq!(picture.chroma().bytes(), [105, 205]);
    }

    #[test]
    fn a_picture_of_odd_size_keeps_its_last_row_and_column() {
        // Three rows of three pixels: each row holds two pairs.
        let yuyv = [
            [1, 100, 2, 200, 3, 90, 0, 190],
            [4, 110, 5, 210, 6, 80, 0, 180],
            [7, 120, 8, 220, 9, 70, 0, 170],
        ]
        .concat();

        let picture = Layout::new(3, 3, 8, Packing::Yuyv).unwrap().convert(&yuyv).unwrap();

        assert_eq!(picture.luma().bytes(), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(picture.chroma().bytes(), [105, 205, 85, 185, 120, 220, 70, 170]);
    }

    #[test]
    fn a_converted_picture_is_packed_for_a_gpu_encoder() {
        let yuyv = [10, 100, 20, 200, 0, 0, 30, 110, 40, 210];

        let picture = Layout::new(2, 2, 6, Packing::Yuyv).unwrap().convert(&yuyv).unwrap();

        assert_eq!(picture.packed(), Some([10, 20, 30, 40, 105, 205].as_slice()));
    }

    #[test]
    fn a_frame_cut_short_is_no_picture() {
        assert!(Layout::new(2, 2, 6, Packing::Yuyv).unwrap().convert(&[0; 9]).is_none());
    }

    #[test]
    fn a_size_no_frame_has_is_no_layout() {
        assert_eq!(
            Layout::new(2, 2, 3, Packing::Yuyv),
            None,
            "rows closer than their pixels"
        );
        assert_eq!(Layout::new(0, 0, 0, Packing::Yuyv), None);
        assert_eq!(Layout::new(2, 0, 4, Packing::Yuyv), None);
    }

    #[test]
    fn a_camera_the_system_fails_is_named_by_what_happened() {
        let camera = "Integrated Camera".to_owned();

        assert_eq!(
            failed(CameraStep::Configure, libc::EBUSY),
            CameraError::InUse { camera: camera.clone() }
        );
        assert_eq!(
            failed(CameraStep::Capture, libc::ENODEV),
            CameraError::Disconnected { camera: camera.clone() }
        );
        assert_eq!(
            failed(CameraStep::Open, libc::ENOENT),
            CameraError::Disconnected { camera }
        );
        assert_eq!(
            failed(CameraStep::Open, libc::EACCES),
            CameraError::NotPermitted { path: NODE.to_owned() }
        );
    }

    #[test]
    fn a_failure_with_no_variant_keeps_its_step_code_and_text() {
        assert_eq!(
            failed(CameraStep::Capture, libc::EIO),
            CameraError::Failed {
                camera: "Integrated Camera".to_owned(),
                step: CameraStep::Capture,
                code: "os error 5".to_owned(),
                text: "Input/output error".to_owned(),
            }
        );
    }

    #[test]
    fn a_camera_that_gives_neither_yuyv_nor_uyvy_is_named_with_its_format() {
        let mut motion_jpeg = Format::new(1280, 720, FourCC::new(b"MJPG"));
        motion_jpeg.stride = 0;

        assert_eq!(
            Layout::of(&motion_jpeg, "Integrated Camera"),
            Err(CameraError::WrongFormat {
                camera: "Integrated Camera".to_owned(),
                format: "MJPG".to_owned(),
            })
        );
    }

    #[test]
    fn a_yuyv_format_of_a_size_no_frame_has_is_named_with_its_size() {
        let mut narrow_rows = Format::new(640, 480, FourCC::new(&YUYV));
        narrow_rows.stride = 100;

        assert_eq!(
            Layout::of(&narrow_rows, "Integrated Camera"),
            Err(CameraError::UnusableFrameSize {
                camera: "Integrated Camera".to_owned(),
                width: 640,
                height: 480,
                stride: 100,
            })
        );
    }

    #[test]
    fn a_yuyv_format_is_laid_out_as_the_camera_gives_it() {
        let mut yuyv = Format::new(640, 480, FourCC::new(&YUYV));
        yuyv.stride = 1280;

        assert_eq!(
            Layout::of(&yuyv, "Integrated Camera"),
            Ok(Layout {
                width: 640,
                height: 480,
                stride: 1280,
                bytes: 614_400,
                packing: Packing::Yuyv,
            })
        );
    }

    #[test]
    fn a_uyvy_format_is_laid_out_as_the_camera_gives_it() {
        let mut uyvy = Format::new(640, 480, FourCC::new(&UYVY));
        uyvy.stride = 1280;

        assert_eq!(
            Layout::of(&uyvy, "Elgato Facecam"),
            Ok(Layout {
                width: 640,
                height: 480,
                stride: 1280,
                bytes: 614_400,
                packing: Packing::Uyvy,
            })
        );
    }

    #[test]
    fn yuyv_is_asked_for_when_the_camera_offers_it_even_after_uyvy() {
        let offered = [FourCC::new(&UYVY), FourCC::new(&YUYV)];

        assert_eq!(Packing::asked(&offered), FourCC::new(&YUYV));
    }

    #[test]
    fn uyvy_is_asked_for_when_the_camera_offers_it_and_no_yuyv() {
        let offered = [FourCC::new(&UYVY), FourCC::new(b"MJPG")];

        assert_eq!(Packing::asked(&offered), FourCC::new(&UYVY));
    }

    #[test]
    fn yuyv_is_asked_for_when_the_camera_offers_neither() {
        let offered = [FourCC::new(b"MJPG")];

        assert_eq!(Packing::asked(&offered), FourCC::new(&YUYV));
    }

    #[test]
    fn a_wait_for_a_frame_that_runs_out_doesnt_stop_the_capture() {
        let waiting = Failure {
            camera: "Integrated Camera",
            path: Path::new(NODE),
            step: CameraStep::Capture,
            error: io::Error::new(io::ErrorKind::TimedOut, "VIDIOC_DQBUF"),
        };

        assert_eq!(waiting.while_reading(), None);
    }

    #[test]
    fn a_frame_that_cant_be_read_stops_the_capture() {
        let unplugged = Failure {
            camera: "Integrated Camera",
            path: Path::new(NODE),
            step: CameraStep::Capture,
            error: io::Error::from_raw_os_error(libc::ENODEV),
        };

        assert_eq!(
            unplugged.while_reading(),
            Some(CameraError::Disconnected {
                camera: "Integrated Camera".to_owned()
            })
        );
    }

    #[test]
    fn the_first_camera_is_the_default() {
        let nodes = Nodes {
            cameras: vec![node("Integrated Camera"), node("HD Webcam")],
            denied: None,
        };

        assert_eq!(
            nodes
                .chosen(&CameraChoice::SystemDefault)
                .map(|node| node.name.as_str()),
            Ok("Integrated Camera")
        );
    }

    #[test]
    fn cameras_the_account_cant_open_arent_no_camera() {
        let denied = Nodes {
            cameras: Vec::new(),
            denied: Some(PathBuf::from(NODE)),
        };
        let none = Nodes {
            cameras: Vec::new(),
            denied: None,
        };

        assert_eq!(
            denied.chosen(&CameraChoice::SystemDefault).err(),
            Some(CameraError::NotPermitted { path: NODE.to_owned() })
        );
        assert_eq!(
            none.chosen(&CameraChoice::SystemDefault).err(),
            Some(CameraError::NoCamera)
        );
        assert_eq!(none.listed(), Cameras::default());
    }
}
