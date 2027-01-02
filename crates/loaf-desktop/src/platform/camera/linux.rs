//! The machine's cameras and their capture through `PipeWire`: on the
//! connection the desktop's camera portal opens, or on the session's own
//! `PipeWire` on a desktop with no camera portal. A camera is asked for
//! NV12, or YUY2 when it has none; either becomes the packed NV12 that is
//! both encoded and drawn.

use alloc::sync::Arc;

use gpui::{SurfaceSource, VideoRotation, VideoStream};
use livekit::webrtc::native::yuv_helper::yuy2_to_nv12;
use loaf_codecs::{CapturedPicture, Nv12Picture, Size};
use loaf_core::calls::{CameraChoice, CameraError, Cameras};

mod nodes;
mod portal;

use self::nodes::Nodes;
use self::portal::Reach;
use super::{CAPTURE_HEIGHT, CAPTURE_WIDTH, Captured};
use crate::platform::pipewire_video::{
    AfterEvent, Asked, NodeEnd, NodeEvent, NodeFrame, NodeVideo, PipeWireError, Remote,
};
use crate::platform::pixels::Nv12Pixels;

/// The frames a second a camera is asked for.
const FRAMES_A_SECOND: u32 = 30;

/// The machine's cameras, the first being the default. Behind a portal
/// that hasn't let this app in, they are unlisted when it says the machine
/// has one.
#[must_use]
pub fn list() -> Cameras {
    match portal::find_cameras() {
        Reach::Open(remote) => match Nodes::read(&remote) {
            Ok(nodes) => nodes.listed(),
            Err(error) => {
                tracing::warn!(%error, "PipeWire's cameras weren't read");
                Cameras::default()
            }
        },
        Reach::Closed { has_camera } => NotLetIn { has_camera }.into(),
        Reach::Failed { text } => {
            tracing::warn!(error = text, "the camera portal failed: no camera is listed");
            Cameras::default()
        }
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
        let frame = Nv12Pixels::frame_on(self.picture.clone(), &self.stream, VideoRotation::None);
        frame.ok().map(SurfaceSource::from)
    }
}

/// A camera being captured. Dropping it stops the camera.
pub struct Capture {
    /// The camera node's frames.
    #[expect(dead_code, reason = "held: dropping it disconnects from the camera")]
    video: NodeVideo,
}

impl Capture {
    /// Starts capturing the camera `choice` stands for at 1280 by 720, or
    /// the nearest size it gives: the chosen one when the machine has it,
    /// the first otherwise. `on_event` gets each frame and, once, why the
    /// camera stopped.
    ///
    /// # Errors
    ///
    /// [`CameraError::AccessRefused`] behind a portal that hasn't let this
    /// app in, [`CameraError::AccessNotAsked`] when the portal failed,
    /// [`CameraError::NoCamera`] when the machine has no camera,
    /// [`CameraError::NoPortalNorPipeWire`] on a desktop with no camera
    /// portal whose `PipeWire` didn't connect, and otherwise
    /// [`CameraError::PipeWire`] with why `PipeWire` gives no frames.
    pub fn start(
        choice: &CameraChoice,
        on_event: impl Fn(Captured) + Send + Sync + 'static,
    ) -> Result<Self, CameraError> {
        let remote = match portal::find_cameras() {
            Reach::Open(remote) => remote,
            Reach::Closed { has_camera } => return Err(NotLetIn { has_camera }.into()),
            Reach::Failed { text } => return Err(CameraError::AccessNotAsked { text }),
        };
        let nodes = Nodes::read(&remote).map_err(|error| Unread { remote: &remote, error })?;
        let node = nodes.chosen(choice)?;
        let (camera, opened) = (node.name.clone(), node.name.clone());
        let video = NodeVideo::start(remote, node.id, FRAMES_A_SECOND, move || {
            let stream = Arc::new(VideoStream::new());
            let asked = Asked::Camera {
                width: CAPTURE_WIDTH,
                height: CAPTURE_HEIGHT,
            };
            let hand_over = move |event: NodeEvent<'_>| {
                match event {
                    NodeEvent::Frame(frame) => {
                        if let Some(picture) = picture_of(&frame) {
                            on_event(Captured::Frame(CameraFrame {
                                picture,
                                stream: Arc::clone(&stream),
                            }));
                        } else {
                            tracing::debug!("a camera's frame that is no picture was skipped");
                        }
                    }
                    NodeEvent::Ended(end) => on_event(Captured::Stopped(Ended { camera: &camera, end }.into())),
                }
                AfterEvent::GoOn
            };
            (asked, hand_over)
        })
        .map_err(|error| Failure {
            camera: Some(&opened),
            error,
        })?;
        Ok(Self { video })
    }
}

/// A portal that hasn't let this app in.
struct NotLetIn {
    /// Whether it says the machine has a camera.
    has_camera: bool,
}

impl From<NotLetIn> for Cameras {
    /// The cameras the app sees: unlisted ones, or none.
    fn from(portal: NotLetIn) -> Self {
        if portal.has_camera {
            Self::Unlisted
        } else {
            Self::default()
        }
    }
}

impl From<NotLetIn> for CameraError {
    /// Why no camera is captured: the portal refuses the one the machine
    /// has, or the machine has none.
    fn from(portal: NotLetIn) -> Self {
        if portal.has_camera {
            Self::AccessRefused
        } else {
            Self::NoCamera
        }
    }
}

/// The cameras at `remote`, which `PipeWire` didn't list.
struct Unread<'remote> {
    /// Where they were read.
    remote: &'remote Remote,
    /// `PipeWire`'s error.
    error: PipeWireError,
}

impl From<Unread<'_>> for CameraError {
    /// Why no camera is captured. The session's own `PipeWire` is read on
    /// a desktop with no camera portal, so one that didn't connect there
    /// names both.
    fn from(unread: Unread<'_>) -> Self {
        match (unread.remote, unread.error) {
            (Remote::Session, PipeWireError::NotLoaded(text) | PipeWireError::NotConnected(text)) => {
                Self::NoPortalNorPipeWire { text }
            }
            (Remote::Session | Remote::Handed(_), error) => Failure { camera: None, error }.into(),
        }
    }
}

/// A failure of `PipeWire`'s to give a camera's frames.
struct Failure<'camera> {
    /// The camera's name; `None` when the cameras weren't listed yet.
    camera: Option<&'camera str>,
    /// `PipeWire`'s error.
    error: PipeWireError,
}

impl From<Failure<'_>> for CameraError {
    fn from(failure: Failure<'_>) -> Self {
        Self::PipeWire {
            camera: failure.camera.map(ToOwned::to_owned),
            step: (&failure.error).into(),
            text: failure.error.to_string(),
        }
    }
}

/// A camera whose node gives no more frames.
struct Ended<'camera> {
    /// The camera's name.
    camera: &'camera str,
    /// Why the node gives no more.
    end: NodeEnd,
}

impl From<Ended<'_>> for CameraError {
    /// Why the camera stopped: its node went away when it was
    /// disconnected, and otherwise `PipeWire` failed it.
    fn from(ended: Ended<'_>) -> Self {
        match ended.end {
            NodeEnd::Finished => Self::Disconnected {
                camera: ended.camera.to_owned(),
            },
            NodeEnd::Failed(error) => Failure {
                camera: Some(ended.camera),
                error,
            }
            .into(),
        }
    }
}

/// The NV12 picture of `frame`, in the colour the camera gives, its rows
/// packed in one piece of memory as a GPU's encoder takes them. NV12 is
/// copied there row by row, without what pads its rows; YUY2 is converted
/// by libyuv in one pass, each pair of rows giving one row of chroma, the
/// mean of the two rows' samples. `None` for a frame shorter than its
/// picture, and for one that isn't a camera's.
fn picture_of(frame: &NodeFrame<'_>) -> Option<Nv12Picture> {
    match *frame {
        NodeFrame::Nv12 {
            size,
            colour,
            luma_stride,
            chroma_stride,
            luma,
            chroma,
        } => {
            let rows = PackedRows::of(size)?;
            let mut packed = Vec::with_capacity(rows.bytes);
            append_rows(
                &mut packed,
                luma,
                usize::try_from(luma_stride).ok()?,
                rows.width,
                rows.height,
            )?;
            append_rows(
                &mut packed,
                chroma,
                usize::try_from(chroma_stride).ok()?,
                rows.chroma_row,
                rows.chroma_rows,
            )?;
            Nv12Picture::from_packed(packed, size, colour)
        }
        NodeFrame::Yuy2 {
            size,
            colour,
            stride,
            pixels,
        } => {
            let rows = PackedRows::of(size)?;
            let row = rows.width.div_ceil(2).checked_mul(4)?;
            let apart = usize::try_from(stride).ok()?;
            let whole = apart.checked_mul(rows.height.checked_sub(1)?)?.checked_add(row)?;
            if apart < row || pixels.len() < whole {
                return None;
            }
            let mut packed = vec![0; rows.bytes];
            let (luma, chroma) = packed.split_at_mut(rows.luma_bytes);
            yuy2_to_nv12(
                pixels,
                stride,
                luma,
                size.width(),
                chroma,
                u32::try_from(rows.chroma_row).ok()?,
                i32::try_from(size.width()).ok()?,
                i32::try_from(size.height()).ok()?,
            );
            Nv12Picture::from_packed(packed, size, colour)
        }
        NodeFrame::Gpu(_)
        | NodeFrame::Memory {
            layout: _,
            size: _,
            stride: _,
            pixels: _,
        } => None,
    }
}

/// How the rows of an NV12 picture lie packed in one piece of memory.
struct PackedRows {
    /// The bytes of a luma row: the picture's width.
    width: usize,
    /// The luma rows: the picture's height.
    height: usize,
    /// The bytes of a chroma row: one pair for every two pixels.
    chroma_row: usize,
    /// The chroma rows: one for every two of luma.
    chroma_rows: usize,
    /// The bytes of every luma row.
    luma_bytes: usize,
    /// The bytes of every row.
    bytes: usize,
}

impl PackedRows {
    /// The rows of a picture of `size`; `None` for a size whose rows this
    /// machine can't count.
    fn of(size: Size) -> Option<Self> {
        let (width, height) = (
            usize::try_from(size.width()).ok()?,
            usize::try_from(size.height()).ok()?,
        );
        let (chroma_row, chroma_rows) = (width.div_ceil(2).checked_mul(2)?, height.div_ceil(2));
        let luma_bytes = width.checked_mul(height)?;
        Some(Self {
            width,
            height,
            chroma_row,
            chroma_rows,
            luma_bytes,
            bytes: luma_bytes.checked_add(chroma_row.checked_mul(chroma_rows)?)?,
        })
    }
}

/// Appends to `packed` the first `row` bytes of each of `count` rows that
/// start `stride` bytes apart in `rows`; `None` when `rows` ends before
/// the last does.
fn append_rows(packed: &mut Vec<u8>, rows: &[u8], stride: usize, row: usize, count: usize) -> Option<()> {
    for index in 0..count {
        let start = index.checked_mul(stride)?;
        packed.extend_from_slice(rows.get(start..start.checked_add(row)?)?);
    }
    Some(())
}

#[cfg(test)]
mod unit_tests {
    use std::fs::File;

    use loaf_codecs::{Colour, Matrix, Range};
    use loaf_core::calls::PipeWireStep;

    use super::*;
    use crate::platform::pipewire_video::RgbLayout;

    /// What a webcam that says nothing of its colour gives.
    const BT601: Colour = Colour::new(Matrix::Bt601, Range::Limited);

    /// A YUY2 frame of `width` by `height` in `pixels`, its rows `stride`
    /// apart.
    fn yuy2(width: u32, height: u32, stride: u32, pixels: &[u8]) -> NodeFrame<'_> {
        NodeFrame::Yuy2 {
            size: Size::new(width, height).unwrap(),
            colour: BT601,
            stride,
            pixels,
        }
    }

    #[test]
    fn nv12_with_padded_rows_becomes_a_packed_picture() {
        // Two rows of two pixels, each row padded to four bytes.
        let full = Colour::new(Matrix::Bt709, Range::Full);
        let frame = NodeFrame::Nv12 {
            size: Size::new(2, 2).unwrap(),
            colour: full,
            luma_stride: 4,
            chroma_stride: 4,
            luma: &[10, 20, 0, 0, 30, 40],
            chroma: &[105, 205],
        };

        let picture = picture_of(&frame).unwrap();

        assert_eq!((picture.size().width(), picture.size().height()), (2, 2));
        assert_eq!(picture.packed(), Some([10, 20, 30, 40, 105, 205].as_slice()));
        assert_eq!(picture.colour(), full);
    }

    #[test]
    fn yuy2_becomes_nv12_of_its_size() {
        // Two rows of two pixels, each row padded to six bytes.
        let picture = picture_of(&yuy2(2, 2, 6, &[10, 100, 20, 200, 0, 0, 30, 110, 40, 210])).unwrap();

        assert_eq!((picture.size().width(), picture.size().height()), (2, 2));
        assert_eq!(picture.packed(), Some([10, 20, 30, 40, 105, 205].as_slice()));
        assert_eq!(picture.colour(), BT601);
    }

    #[test]
    fn a_picture_of_odd_size_keeps_its_last_row_and_column() {
        // Three rows of three pixels: each YUY2 row holds two pairs.
        let yuyv = [
            [1, 100, 2, 200, 3, 90, 0, 190],
            [4, 110, 5, 210, 6, 80, 0, 180],
            [7, 120, 8, 220, 9, 70, 0, 170],
        ]
        .concat();
        // The same size as NV12: two rows of two chroma pairs, six bytes apart.
        let nv12 = NodeFrame::Nv12 {
            size: Size::new(3, 3).unwrap(),
            colour: BT601,
            luma_stride: 4,
            chroma_stride: 6,
            luma: &[1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9],
            chroma: &[100, 200, 90, 190, 0, 0, 120, 220, 70, 170],
        };

        let from_yuy2 = picture_of(&yuy2(3, 3, 8, &yuyv)).unwrap();
        let from_nv12 = picture_of(&nv12).unwrap();

        assert_eq!(from_yuy2.luma().bytes(), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(from_yuy2.chroma().bytes(), [105, 205, 85, 185, 120, 220, 70, 170]);
        assert_eq!(from_nv12.luma().bytes(), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(from_nv12.chroma().bytes(), [100, 200, 90, 190, 120, 220, 70, 170]);
    }

    #[test]
    fn a_frame_cut_short_is_no_picture() {
        let short_luma = NodeFrame::Nv12 {
            size: Size::new(2, 2).unwrap(),
            colour: BT601,
            luma_stride: 4,
            chroma_stride: 4,
            luma: &[10, 20, 0, 0, 30],
            chroma: &[105, 205],
        };

        assert!(picture_of(&yuy2(2, 2, 6, &[0; 9])).is_none());
        assert!(
            picture_of(&yuy2(2, 2, 3, &[0; 10])).is_none(),
            "rows closer than their pixels"
        );
        assert!(picture_of(&short_luma).is_none());
    }

    #[test]
    fn a_screens_frame_is_no_picture() {
        let frame = NodeFrame::Memory {
            layout: RgbLayout::Bgrx,
            size: Size::new(1, 1).unwrap(),
            stride: 4,
            pixels: &[0; 4],
        };

        assert!(picture_of(&frame).is_none());
    }

    #[test]
    fn a_node_that_goes_away_is_a_disconnected_camera() {
        let ended = Ended {
            camera: "HD Webcam",
            end: NodeEnd::Finished,
        };

        assert_eq!(
            CameraError::from(ended),
            CameraError::Disconnected {
                camera: "HD Webcam".to_owned()
            }
        );
    }

    #[test]
    fn a_pipewire_failure_keeps_its_step_and_text() {
        let stopped = Ended {
            camera: "HD Webcam",
            end: NodeEnd::Failed(PipeWireError::Stream("no more input formats".to_owned())),
        };
        let not_opened = Failure {
            camera: Some("HD Webcam"),
            error: PipeWireError::NotConnected("no such node".to_owned()),
        };

        assert_eq!(
            CameraError::from(stopped),
            CameraError::PipeWire {
                camera: Some("HD Webcam".to_owned()),
                step: PipeWireStep::Capture,
                text: "no more input formats".to_owned(),
            }
        );
        assert_eq!(
            CameraError::from(not_opened),
            CameraError::PipeWire {
                camera: Some("HD Webcam".to_owned()),
                step: PipeWireStep::Connect,
                text: "no such node".to_owned(),
            }
        );
    }

    #[test]
    fn a_closed_remote_is_refused_or_no_camera() {
        assert_eq!(
            CameraError::from(NotLetIn { has_camera: true }),
            CameraError::AccessRefused
        );
        assert_eq!(CameraError::from(NotLetIn { has_camera: false }), CameraError::NoCamera);
    }

    #[test]
    fn a_closed_remote_with_a_camera_lists_the_default_alone() {
        assert_eq!(Cameras::from(NotLetIn { has_camera: true }), Cameras::Unlisted);
    }

    #[test]
    fn a_closed_remote_with_none_lists_nothing() {
        assert_eq!(Cameras::from(NotLetIn { has_camera: false }), Cameras::default());
    }

    #[test]
    fn with_no_portal_a_pipewire_that_doesnt_connect_names_both() {
        let refused = || PipeWireError::NotConnected("Host is down".to_owned());
        let handed = Remote::Handed(File::open("/dev/null").unwrap().into());

        let on_session = Unread {
            remote: &Remote::Session,
            error: refused(),
        };
        let not_loaded = Unread {
            remote: &Remote::Session,
            error: PipeWireError::NotLoaded("libpipewire-0.3.so.0: cannot open".to_owned()),
        };
        let on_portal = Unread {
            remote: &handed,
            error: refused(),
        };

        assert_eq!(
            CameraError::from(on_session),
            CameraError::NoPortalNorPipeWire {
                text: "Host is down".to_owned()
            }
        );
        assert_eq!(
            CameraError::from(not_loaded),
            CameraError::NoPortalNorPipeWire {
                text: "libpipewire-0.3.so.0: cannot open".to_owned()
            }
        );
        assert_eq!(
            CameraError::from(on_portal),
            CameraError::PipeWire {
                camera: None,
                step: PipeWireStep::Connect,
                text: "Host is down".to_owned(),
            }
        );
    }

    #[test]
    fn a_pipewire_that_fails_after_connecting_with_no_portal_keeps_its_step() {
        let unread = Unread {
            remote: &Remote::Session,
            error: PipeWireError::Stream("connection error".to_owned()),
        };

        assert_eq!(
            CameraError::from(unread),
            CameraError::PipeWire {
                camera: None,
                step: PipeWireStep::Capture,
                text: "connection error".to_owned(),
            }
        );
    }
}
