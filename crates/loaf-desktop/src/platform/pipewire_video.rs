//! The video frames of one `PipeWire` node: a screen's, as packed RGB in a
//! GPU buffer or in memory, or a camera's, as NV12 or YUY2 in memory. It
//! knows nothing of where the node came from.

use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::mpsc::sync_channel;
use std::thread::{self, JoinHandle};

use kodecs_pipewire::channel::{Receiver, Sender, channel};
use kodecs_pipewire::context::ContextRc;
use kodecs_pipewire::core::{CoreRc, Listener};
use kodecs_pipewire::keys;
use kodecs_pipewire::main_loop::MainLoopRc;
use kodecs_pipewire::properties::properties;
use kodecs_pipewire::spa::buffer::meta::MetaType;
use kodecs_pipewire::spa::buffer::{ChunkFlags, Data, DataType};
use kodecs_pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use kodecs_pipewire::spa::param::video::{VideoColorMatrix, VideoColorRange, VideoFlags, VideoFormat, VideoInfoRaw};
use kodecs_pipewire::spa::param::{ParamBuffers, ParamMeta, ParamType};
use kodecs_pipewire::spa::pod::{self, ChoiceValue, Object, PodBuf, Property, PropertyFlags, Value};
use kodecs_pipewire::spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Rectangle, Region, SpaTypes};
use kodecs_pipewire::stream::{Connect, Input, InputStream, Stream, StreamFlags, StreamListener, StreamState};
use loaf_codecs::{Colour, DrmFormat, GpuPicture, GpuPlane, Matrix, Range, Size};
use loaf_core::calls::PipeWireStep;

/// The name of the thread a node's frames arrive on.
const THREAD: &str = "pipewire-video";

/// The bytes of one packed RGB pixel.
const PIXEL_BYTES: u32 = 4;

/// The size the offer names first; the node answers with its own.
const USUAL_SIZE: Rectangle = Rectangle {
    width: 1920,
    height: 1080,
};

/// The largest side the offer takes.
const LARGEST_SIDE: u32 = 0x4000;

/// The bytes of the record a buffer's crop region arrives in.
const CROP_RECORD_BYTES: i32 = 16;

/// The object id `PipeWire`'s errors name the connection itself by.
const CONNECTION: u32 = 0;

/// Where `PipeWire` is reached.
#[derive(Debug)]
pub(crate) enum Remote {
    /// On a connection handed over, as a portal's is.
    Handed(OwnedFd),
    /// The session's own `PipeWire`.
    Session,
}

impl Remote {
    /// Connects to `PipeWire` here, its events arriving on `main_loop`.
    ///
    /// # Errors
    ///
    /// [`PipeWireError::NotConnected`] with `PipeWire`'s own error.
    pub(crate) fn connect(self, main_loop: &MainLoopRc) -> Result<CoreRc, PipeWireError> {
        let context = ContextRc::new(main_loop, None).map_err(|error| not_connected(&error))?;
        match self {
            Self::Handed(connection) => context.connect_fd_rc(connection, None),
            Self::Session => context.connect_rc(None),
        }
        .map_err(|error| not_connected(&error))
    }

    /// The same place again, for a second connection.
    ///
    /// # Errors
    ///
    /// [`PipeWireError::NotConnected`] when the system has no descriptor
    /// left for a connection that was handed over.
    pub(crate) fn try_clone(&self) -> Result<Self, PipeWireError> {
        match self {
            Self::Handed(connection) => connection
                .try_clone()
                .map(Self::Handed)
                .map_err(|error| PipeWireError::NotConnected(error.to_string())),
            Self::Session => Ok(Self::Session),
        }
    }
}

/// What kind of pictures a node is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Asked {
    /// A screen's: packed RGB in the buffers named, a frame each time the
    /// content changes.
    Screen(Buffers),
    /// A camera's: NV12, or YUY2 from a camera with no NV12, in memory at
    /// a steady rate.
    Camera {
        /// The width asked for; a camera without the size gives its
        /// nearest.
        width: u32,
        /// The height asked for.
        height: u32,
    },
}

/// Which buffers a screen's node is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Buffers {
    /// GPU buffers laid out in one of `modifiers`, DRM's names for
    /// layouts, and buffers in memory where the node has none of those.
    Gpu {
        /// The layouts taken.
        modifiers: Vec<u64>,
    },
    /// Buffers in memory.
    Memory,
}

/// The order of a packed pixel's four bytes in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RgbLayout {
    /// Blue, green, red, then a byte that says nothing.
    Bgrx,
    /// Blue, green, red, alpha.
    Bgra,
    /// Red, green, blue, then a byte that says nothing.
    Rgbx,
    /// Red, green, blue, alpha.
    Rgba,
}

impl RgbLayout {
    /// Every layout, in the order they are offered.
    const ALL: [Self; 4] = [Self::Bgrx, Self::Bgra, Self::Rgbx, Self::Rgba];

    /// `PipeWire`'s name for the layout.
    const fn video_format(self) -> VideoFormat {
        match self {
            Self::Bgrx => VideoFormat::BGRx,
            Self::Bgra => VideoFormat::BGRA,
            Self::Rgbx => VideoFormat::RGBx,
            Self::Rgba => VideoFormat::RGBA,
        }
    }

    /// The layout `PipeWire` names `format`, when it is one of these.
    fn of(format: VideoFormat) -> Option<Self> {
        Self::ALL.into_iter().find(|layout| layout.video_format() == format)
    }

    /// DRM's name for the layout, which reads a pixel as one number, so
    /// its letters run the other way: "XR24", "AR24", "XB24" and "AB24",
    /// first letter in the lowest byte.
    const fn drm_format(self) -> DrmFormat {
        DrmFormat(match self {
            Self::Bgrx => 0x3432_5258,
            Self::Bgra => 0x3432_5241,
            Self::Rgbx => 0x3432_4258,
            Self::Rgba => 0x3432_4241,
        })
    }
}

/// One frame of a node, lent for the call that hands it over.
#[derive(Debug)]
pub(crate) enum NodeFrame<'buffer> {
    /// The frame in a GPU buffer. The buffer is the node's again once the
    /// call returns, so it is read before then.
    Gpu(GpuPicture),
    /// The frame in memory.
    Memory {
        /// The order of each pixel's bytes.
        layout: RgbLayout,
        /// The frame's size.
        size: Size,
        /// The bytes from one row's start to the next's.
        stride: u32,
        /// The rows, from the first visible pixel.
        pixels: &'buffer [u8],
    },
    /// A camera's frame as NV12 in memory.
    Nv12 {
        /// The frame's size.
        size: Size,
        /// How its samples stand for colours.
        colour: Colour,
        /// The bytes from one luma row's start to the next's.
        luma_stride: u32,
        /// The bytes from one chroma row's start to the next's.
        chroma_stride: u32,
        /// The luma rows.
        luma: &'buffer [u8],
        /// The rows of chroma pairs, one for every two of luma.
        chroma: &'buffer [u8],
    },
    /// A camera's frame as YUY2 in memory: two pixels in four bytes.
    Yuy2 {
        /// The frame's size.
        size: Size,
        /// How its samples stand for colours.
        colour: Colour,
        /// The bytes from one row's start to the next's.
        stride: u32,
        /// The rows.
        pixels: &'buffer [u8],
    },
}

/// What a node reports, on the thread its frames arrive on.
#[derive(Debug)]
pub(crate) enum NodeEvent<'buffer> {
    /// A frame.
    Frame(NodeFrame<'buffer>),
    /// The node gives no more frames. Reported once.
    Ended(NodeEnd),
}

/// What the stream does after a frame was handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterEvent {
    /// Goes on as it is.
    GoOn,
    /// Asks the node for buffers in memory from here on: its GPU buffers
    /// can't be read.
    TakeMemoryBuffers,
}

/// Why a node gives no more frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NodeEnd {
    /// The node went away, or the connection to it was closed.
    Finished,
    /// It failed.
    Failed(PipeWireError),
}

/// Why `PipeWire` gives no frames of a node.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum PipeWireError {
    /// The `PipeWire` library isn't on this system, or didn't load.
    #[error("{0}")]
    NotLoaded(String),
    /// The connection to `PipeWire`, or the stream on it, wasn't made.
    #[error("{0}")]
    NotConnected(String),
    /// The stream failed.
    #[error("{0}")]
    Stream(String),
}

impl From<&PipeWireError> for PipeWireStep {
    /// What `PipeWire` was doing when it failed with `error`.
    fn from(error: &PipeWireError) -> Self {
        match error {
            PipeWireError::NotLoaded(_) | PipeWireError::NotConnected(_) => Self::Connect,
            PipeWireError::Stream(_) => Self::Capture,
        }
    }
}

/// What the stream's thread is asked from other threads.
enum Command {
    /// Take up to this many frames a second from here on.
    SetFrameRate(u32),
    /// Stop.
    Stop,
}

/// The frames of a node, arriving on a thread of their own. Dropping it
/// disconnects from the node and ends the thread.
pub(crate) struct NodeVideo {
    /// Reaches the stream's thread.
    commands: Sender<Command>,
    /// The thread; `None` once it was joined.
    thread: Option<JoinHandle<()>>,
}

impl NodeVideo {
    /// Connects to `node` at `remote` and asks it for frames at up to
    /// `frames_a_second`. `make_on_event` runs on the stream's thread
    /// before it connects: it gives the pictures to ask for, and what gets
    /// each frame and then the node's end there.
    ///
    /// # Errors
    ///
    /// [`PipeWireError::NotLoaded`] when the `PipeWire` library didn't load,
    /// and [`PipeWireError::NotConnected`] when the connection or the
    /// stream wasn't made.
    pub(crate) fn start<OnEvent>(
        remote: Remote,
        node: u32,
        frames_a_second: u32,
        make_on_event: impl FnOnce() -> (Asked, OnEvent) + Send + 'static,
    ) -> Result<Self, PipeWireError>
    where
        OnEvent: FnMut(NodeEvent<'_>) -> AfterEvent + 'static,
    {
        kodecs_pipewire::load().map_err(|error| PipeWireError::NotLoaded(error.to_string()))?;
        let (commands, taken) = channel().map_err(|error| not_connected(&error))?;
        let (report_start, start) = sync_channel(1);
        let thread = thread::Builder::new()
            .name(THREAD.to_owned())
            .spawn(move || {
                let (asked, on_event) = make_on_event();
                let offer = Offer { asked, frames_a_second };
                let connected = Connected::new(remote, node, offer, on_event);
                let (connected, started) = match connected {
                    Ok(connected) => (Some(connected), Ok(())),
                    Err(error) => (None, Err(error)),
                };
                // Whoever started this waits for the answer.
                drop(report_start.send(started));
                if let Some(connected) = connected {
                    connected.run(taken);
                }
            })
            .map_err(|error| PipeWireError::NotConnected(format!("the {THREAD} thread didn't start: {error}")))?;
        match start.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                thread: Some(thread),
            }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(PipeWireError::NotConnected(format!(
                "the {THREAD} thread ended before it connected"
            ))),
        }
    }

    /// Takes up to `frames_a_second` from here on.
    pub(crate) fn set_frame_rate(&self, frames_a_second: u32) {
        // A thread that ended takes no more.
        drop(self.commands.send(Command::SetFrameRate(frames_a_second)));
    }
}

impl Drop for NodeVideo {
    fn drop(&mut self) {
        drop(self.commands.send(Command::Stop));
        if let Some(thread) = self.thread.take() {
            // A thread that panicked has ended all the same.
            drop(thread.join());
        }
    }
}

/// `PipeWire`'s `error` as a connection that wasn't made.
pub(crate) fn not_connected(error: &kodecs_pipewire::Error) -> PipeWireError {
    PipeWireError::NotConnected(error.to_string())
}

/// What a node is asked for.
#[derive(Debug, Clone)]
struct Offer {
    /// Which pictures.
    asked: Asked,
    /// The most frames a second.
    frames_a_second: u32,
}

impl Offer {
    /// The formats offered, the ones liked best first. A screen's: each
    /// layout in a GPU buffer, when those are asked for, then each in
    /// memory. A camera's: NV12, which is copied, then YUY2, which is
    /// converted.
    fn formats(&self) -> Vec<Object> {
        let buffers = match &self.asked {
            Asked::Screen(buffers) => buffers,
            Asked::Camera { width, height } => {
                return [VideoFormat::NV12, VideoFormat::YUY2]
                    .map(|format| self.camera_format(format, *width, *height))
                    .into();
            }
        };
        let on_gpu = match buffers {
            Buffers::Gpu { modifiers } if !modifiers.is_empty() => Some(modifiers.as_slice()),
            Buffers::Gpu { modifiers: _ } | Buffers::Memory => None,
        };
        let on_gpu = on_gpu
            .into_iter()
            .flat_map(|modifiers| RgbLayout::ALL.map(|layout| self.format(layout, Some(modifiers))));
        let in_memory = RgbLayout::ALL.map(|layout| self.format(layout, None));
        on_gpu.chain(in_memory).collect()
    }

    /// One format offered to a camera: `format` in memory at `width` by
    /// `height` or the nearest the camera has, at the offer's rate or the
    /// nearest below.
    fn camera_format(&self, format: VideoFormat, width: u32, height: u32) -> Object {
        let frames = self.frames_a_second.max(1);
        pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            pod::property!(FormatProperties::VideoFormat, Id, format),
            pod::property!(
                FormatProperties::VideoSize,
                Value::Choice(ChoiceValue::Rectangle(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Rectangle { width, height },
                        min: Rectangle { width: 1, height: 1 },
                        max: Rectangle {
                            width: LARGEST_SIDE,
                            height: LARGEST_SIDE,
                        },
                    },
                )))
            ),
            pod::property!(
                FormatProperties::VideoFramerate,
                Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction { num: frames, denom: 1 },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction { num: frames, denom: 1 },
                    },
                )))
            ),
        )
    }

    /// One format offered to a screen: `layout` at any size, at whatever
    /// rate the node has frames up to the offer's, in a GPU buffer laid
    /// out in one of `modifiers` when there are any.
    fn format(&self, layout: RgbLayout, modifiers: Option<&[u64]>) -> Object {
        let frames = self.frames_a_second.max(1);
        let mut format = pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            pod::property!(FormatProperties::VideoFormat, Id, layout.video_format()),
            pod::property!(
                FormatProperties::VideoSize,
                Value::Choice(ChoiceValue::Rectangle(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: USUAL_SIZE,
                        min: Rectangle { width: 1, height: 1 },
                        max: Rectangle {
                            width: LARGEST_SIDE,
                            height: LARGEST_SIDE,
                        },
                    },
                )))
            ),
            // No fixed rate: a frame comes when the content changes.
            pod::property!(
                FormatProperties::VideoFramerate,
                Fraction,
                Fraction { num: 0, denom: 1 }
            ),
            pod::property!(
                FormatProperties::VideoMaxFramerate,
                Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction { num: frames, denom: 1 },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction { num: frames, denom: 1 },
                    },
                )))
            ),
        );
        if let Some((first, modifiers)) = modifiers.and_then(|modifiers| Some((*modifiers.first()?, modifiers))) {
            format.properties.push(Property {
                key: FormatProperties::VideoModifier.as_raw(),
                // The node picks the one it allocates with.
                flags: PropertyFlags::MANDATORY | PropertyFlags::DONT_FIXATE,
                value: Value::Choice(ChoiceValue::Long(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Enum {
                        default: modifier_value(first),
                        alternatives: modifiers.iter().copied().map(modifier_value).collect(),
                    },
                ))),
            });
        }
        format
    }
}

/// `modifier` as `PipeWire` carries it: the same bits, signed.
const fn modifier_value(modifier: u64) -> i64 {
    modifier.cast_signed()
}

/// Where a negotiated format's buffers are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Storage {
    /// On the GPU, laid out as `modifier` says.
    Gpu {
        /// The layout, as DRM names it.
        modifier: u64,
    },
    /// In memory.
    Memory,
}

/// How a frame's pixels are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Packed RGB, in this order of bytes.
    Rgb(RgbLayout),
    /// NV12, whose samples stand for colours as said.
    Nv12(Colour),
    /// YUY2, whose samples stand for colours as said.
    Yuy2(Colour),
}

impl Layout {
    /// The layout `info` describes; `None` for one that isn't offered.
    fn of(info: VideoInfoRaw) -> Option<Self> {
        let format = info.format();
        if format == VideoFormat::NV12 {
            Some(Self::Nv12(colour_of(info)))
        } else if format == VideoFormat::YUY2 {
            Some(Self::Yuy2(colour_of(info)))
        } else {
            RgbLayout::of(format).map(Self::Rgb)
        }
    }
}

/// How the samples of a camera's frames stand for colours, as `info` says:
/// BT.601 in limited range where it names no matrix or no range, which is
/// what a webcam that says nothing gives.
fn colour_of(info: VideoInfoRaw) -> Colour {
    let matrix = info.color_matrix();
    let matrix = if matrix == VideoColorMatrix::BT709 {
        Matrix::Bt709
    } else if matrix == VideoColorMatrix::BT2020 {
        Matrix::Bt2020
    } else if matrix == VideoColorMatrix::SMPTE240M {
        Matrix::Smpte240m
    } else {
        Matrix::Bt601
    };
    let range = if info.color_range() == VideoColorRange::Full {
        Range::Full
    } else {
        Range::Limited
    };
    Colour::new(matrix, range)
}

/// The format a node and the stream agreed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Format {
    /// How each buffer's picture is laid out.
    layout: Layout,
    /// The size of each buffer's picture.
    size: Size,
    /// Where the buffers are.
    storage: Storage,
}

impl Format {
    /// The format `info` describes; `None` for a layout that wasn't
    /// offered, or an empty size.
    fn of(info: VideoInfoRaw) -> Option<Self> {
        let size = info.size();
        Some(Self {
            layout: Layout::of(info)?,
            size: Size::new(size.width, size.height)?,
            storage: if info.flags().contains(VideoFlags::MODIFIER) {
                Storage::Gpu {
                    modifier: info.modifier(),
                }
            } else {
                Storage::Memory
            },
        })
    }

    /// What the node is told once the format is agreed: where its buffers
    /// are to be, and for a screen's that each may say which part of it is
    /// the picture.
    fn buffer_params(self) -> Vec<Object> {
        let kinds = match self.storage {
            Storage::Gpu { modifier: _ } => bit_of(DataType::DmaBuf),
            Storage::Memory => bit_of(DataType::MemFd) | bit_of(DataType::MemPtr),
        };
        let buffers = pod::object!(
            SpaTypes::ObjectParamBuffers,
            ParamType::Buffers,
            pod::property!(
                ParamBuffers::DataType,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Flags {
                        default: kinds,
                        flags: Vec::new(),
                    },
                )))
            ),
        );
        let crop = pod::object!(
            SpaTypes::ObjectParamMeta,
            ParamType::Meta,
            pod::property!(ParamMeta::Type, Id, MetaType::VideoCrop),
            pod::property!(ParamMeta::Size, Int, CROP_RECORD_BYTES),
        );
        match self.layout {
            Layout::Rgb(_) => vec![buffers, crop],
            Layout::Nv12(_) | Layout::Yuy2(_) => vec![buffers],
        }
    }
}

/// The bit that stands for `kind` among the kinds of buffer.
fn bit_of(kind: DataType) -> i32 {
    1_i32.checked_shl(kind.as_raw()).unwrap_or(0)
}

/// The one plane of a buffer, as `PipeWire` describes it.
#[derive(Debug, Clone, Copy)]
struct Plane<'buffer> {
    /// The buffer's descriptor, when it has one.
    fd: Option<BorrowedFd<'buffer>>,
    /// The buffer's bytes, when it is mapped.
    bytes: Option<&'buffer [u8]>,
    /// Where the picture starts in the buffer.
    offset: u32,
    /// The bytes from one row's start to the next's.
    stride: i32,
    /// The bytes of picture the buffer holds.
    filled: u32,
    /// Whether the node marked what the buffer holds as damaged.
    is_corrupted: bool,
}

impl<'buffer> Plane<'buffer> {
    /// The plane `data` describes; `None` when it carries no chunk.
    fn of(data: &'buffer Data) -> Option<Self> {
        let chunk = data.chunk()?;
        Some(Self {
            fd: data.fd(),
            bytes: data.data(),
            offset: chunk.offset(),
            stride: chunk.stride(),
            filled: chunk.size(),
            is_corrupted: chunk.flags().contains(ChunkFlags::CORRUPTED),
        })
    }
}

/// Why a buffer gave no frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoFrame {
    /// The buffer holds no picture: it is empty or damaged.
    Empty,
    /// The buffer's picture can't be handed on from where it is.
    NotReadable,
}

/// The part of a picture of `size` that `crop` leaves: its left and top
/// edge and its size. A crop that is empty or reaches outside the picture
/// is the node's mistake, and the whole picture stands.
fn visible_part(size: Size, crop: Option<Region>) -> (u32, u32, Size) {
    let whole = (0, 0, size);
    let Some(crop) = crop else {
        return whole;
    };
    let (Ok(left), Ok(top)) = (u32::try_from(crop.position.x), u32::try_from(crop.position.y)) else {
        return whole;
    };
    let fits = |start: u32, length: u32, within: u32| start.checked_add(length).is_some_and(|end| end <= within);
    match Size::new(crop.size.width, crop.size.height) {
        Some(part) if fits(left, part.width(), size.width()) && fits(top, part.height(), size.height()) => {
            (left, top, part)
        }
        Some(_) | None => whole,
    }
}

/// The frame in `planes`, a buffer of `format`; a screen's picture is the
/// part `crop` names.
fn frame_of<'buffer>(
    format: Format,
    crop: Option<Region>,
    planes: &[Plane<'buffer>],
) -> Result<NodeFrame<'buffer>, NoFrame> {
    match (format.layout, planes) {
        (Layout::Rgb(layout), [plane]) => rgb_frame_of(layout, format, crop, *plane),
        // Packed RGB is one plane.
        (Layout::Rgb(_), _) => Err(NoFrame::Empty),
        (Layout::Nv12(colour), [luma, chroma @ ..]) => {
            nv12_frame_of(format.size, colour, *luma, chroma.first().copied())
        }
        (Layout::Yuy2(colour), [plane]) => yuy2_frame_of(format.size, colour, *plane),
        (Layout::Nv12(_) | Layout::Yuy2(_), _) => Err(NoFrame::NotReadable),
    }
}

/// A plane in memory that holds a picture.
#[derive(Debug, Clone, Copy)]
struct Rows<'buffer> {
    /// The plane's bytes.
    bytes: &'buffer [u8],
    /// Where the picture starts in them.
    start: u64,
    /// The bytes from one row's start to the next's.
    stride: u32,
}

impl<'buffer> Rows<'buffer> {
    /// The rows of `plane`.
    ///
    /// # Errors
    ///
    /// [`NoFrame::Empty`] for a plane that is damaged or holds nothing, and
    /// [`NoFrame::NotReadable`] for one that isn't mapped or whose rows run
    /// backwards.
    fn of(plane: Plane<'buffer>) -> Result<Self, NoFrame> {
        if plane.is_corrupted || plane.filled == 0 {
            return Err(NoFrame::Empty);
        }
        Ok(Self {
            bytes: plane.bytes.ok_or(NoFrame::NotReadable)?,
            start: u64::from(plane.offset),
            stride: u32::try_from(plane.stride).map_err(|_negative| NoFrame::NotReadable)?,
        })
    }

    /// `count` rows of `row` bytes each, the first `skipped` rows in;
    /// `None` when the plane ends before the last does, or its rows are
    /// closer than `row`.
    fn span(self, skipped: u32, count: u32, row: u32) -> Option<&'buffer [u8]> {
        let stride = u64::from(self.stride);
        let start = self.start.checked_add(u64::from(skipped).checked_mul(stride)?)?;
        let length = u64::from(count.checked_sub(1)?)
            .checked_mul(stride)?
            .checked_add(u64::from(row))?;
        let start = usize::try_from(start).ok()?;
        let end = start.checked_add(usize::try_from(length).ok()?)?;
        (self.stride >= row).then(|| self.bytes.get(start..end))?
    }
}

/// A camera's NV12 frame of `size`: its chroma rows are in `chroma`, or
/// follow the luma rows in `luma` when the buffer is one plane.
fn nv12_frame_of<'buffer>(
    size: Size,
    colour: Colour,
    luma: Plane<'buffer>,
    chroma: Option<Plane<'buffer>>,
) -> Result<NodeFrame<'buffer>, NoFrame> {
    let luma = Rows::of(luma)?;
    let chroma_rows = size.height().div_ceil(2);
    let chroma_row = size.width().div_ceil(2).checked_mul(2).ok_or(NoFrame::NotReadable)?;
    let (chroma, chroma_stride) = match chroma {
        Some(plane) => {
            let chroma = Rows::of(plane)?;
            (chroma.span(0, chroma_rows, chroma_row), chroma.stride)
        }
        None => (luma.span(size.height(), chroma_rows, chroma_row), luma.stride),
    };
    Ok(NodeFrame::Nv12 {
        size,
        colour,
        luma_stride: luma.stride,
        chroma_stride,
        luma: luma.span(0, size.height(), size.width()).ok_or(NoFrame::NotReadable)?,
        chroma: chroma.ok_or(NoFrame::NotReadable)?,
    })
}

/// A camera's YUY2 frame of `size` in `plane`.
fn yuy2_frame_of(size: Size, colour: Colour, plane: Plane<'_>) -> Result<NodeFrame<'_>, NoFrame> {
    let rows = Rows::of(plane)?;
    let row = size.width().div_ceil(2).checked_mul(4).ok_or(NoFrame::NotReadable)?;
    Ok(NodeFrame::Yuy2 {
        size,
        colour,
        stride: rows.stride,
        pixels: rows.span(0, size.height(), row).ok_or(NoFrame::NotReadable)?,
    })
}

/// A screen's frame in `plane`, a buffer of `format` whose pixels are laid
/// out as `layout` and whose picture is the part `crop` names.
fn rgb_frame_of(
    layout: RgbLayout,
    format: Format,
    crop: Option<Region>,
    plane: Plane<'_>,
) -> Result<NodeFrame<'_>, NoFrame> {
    if plane.is_corrupted {
        return Err(NoFrame::Empty);
    }
    let stride = u32::try_from(plane.stride).map_err(|_negative| NoFrame::NotReadable)?;
    let (left, top, size) = visible_part(format.size, crop);
    match format.storage {
        Storage::Gpu { modifier } => {
            // A GPU buffer is described from its first pixel.
            if (left, top) != (0, 0) {
                return Err(NoFrame::NotReadable);
            }
            let fd = plane.fd.ok_or(NoFrame::NotReadable)?;
            let fd = fd.try_clone_to_owned().map_err(|_no_handle| NoFrame::NotReadable)?;
            let plane = GpuPlane {
                offset: plane.offset,
                pitch: stride,
            };
            GpuPicture::of_rgb(fd, layout.drm_format(), modifier, size, &[plane])
                .map(NodeFrame::Gpu)
                .ok_or(NoFrame::NotReadable)
        }
        Storage::Memory => {
            if plane.filled == 0 {
                return Err(NoFrame::Empty);
            }
            let bytes = plane.bytes.ok_or(NoFrame::NotReadable)?;
            let pixels = rows_of(bytes, plane.offset, stride, left, top, size).ok_or(NoFrame::NotReadable)?;
            Ok(NodeFrame::Memory {
                layout,
                size,
                stride,
                pixels,
            })
        }
    }
}

/// The rows of a picture of `size` in `bytes`, whose picture starts at
/// `offset` with rows `stride` apart, from the pixel `left` and `top` in;
/// `None` when `bytes` ends before the last row does.
fn rows_of(bytes: &[u8], offset: u32, stride: u32, left: u32, top: u32, size: Size) -> Option<&[u8]> {
    let start = u64::from(offset)
        .checked_add(u64::from(top).checked_mul(u64::from(stride))?)?
        .checked_add(u64::from(left).checked_mul(u64::from(PIXEL_BYTES))?)?;
    let last_row = u64::from(size.height().checked_sub(1)?).checked_mul(u64::from(stride))?;
    let length = last_row.checked_add(u64::from(size.width()).checked_mul(u64::from(PIXEL_BYTES))?)?;
    let start = usize::try_from(start).ok()?;
    let end = start.checked_add(usize::try_from(length).ok()?)?;
    bytes.get(start..end)
}

/// Why a stream that went from `old` to `new` gives no more frames, when
/// it doesn't.
fn end_of(old: &StreamState, new: &StreamState) -> Option<NodeEnd> {
    match (old, new) {
        (_, StreamState::Error(text)) => Some(NodeEnd::Failed(PipeWireError::Stream(text.clone()))),
        // A stream that had its node and has none now lost it.
        (StreamState::Paused | StreamState::Streaming, StreamState::Unconnected) => Some(NodeEnd::Finished),
        _ => None,
    }
}

/// Why a connection `PipeWire` reports the error `code` and `message` on
/// gives no more frames: closed from the far side, it is finished.
fn end_of_connection(code: i32, message: &str) -> NodeEnd {
    if code == -libc::EPIPE {
        NodeEnd::Finished
    } else {
        NodeEnd::Failed(PipeWireError::Stream(message.to_owned()))
    }
}

/// What the stream's callbacks share.
struct Shared<OnEvent> {
    /// Gets the frames and the end.
    on_event: RefCell<OnEvent>,
    /// What the node is asked for.
    offer: RefCell<Offer>,
    /// The format agreed on, once one is.
    format: Cell<Option<Format>>,
    /// Whether the end was reported, or is no longer to be.
    has_ended: Cell<bool>,
    /// Whether the last buffer could be read; one that can't is logged
    /// once for a run of them.
    is_readable: Cell<bool>,
}

impl<OnEvent> Shared<OnEvent>
where
    OnEvent: FnMut(NodeEvent<'_>) -> AfterEvent,
{
    /// Reports `end`, unless an end was reported.
    fn end(&self, end: NodeEnd) {
        if !self.has_ended.replace(true) {
            (self.on_event.borrow_mut())(NodeEvent::Ended(end));
        }
    }

    /// Offers the node the formats again, as the offer now stands.
    fn offer_again(&self, stream: &Stream<Input>) {
        let formats = self.offer.borrow().formats();
        if let Err(error) = update_params(stream, &formats) {
            self.end(NodeEnd::Failed(PipeWireError::Stream(error)));
        }
    }

    /// Takes the format the node agreed to in `param`, and tells the node
    /// which buffers go with it.
    fn take_format(&self, stream: &Stream<Input>, param: Option<&pod::Pod>) {
        self.format.set(None);
        let Some(param) = param else {
            return;
        };
        let mut info = VideoInfoRaw::new();
        if info.parse(param).is_err() {
            return;
        }
        let Some(format) = Format::of(info) else {
            return;
        };
        self.format.set(Some(format));
        if let Err(error) = update_params(stream, &format.buffer_params()) {
            self.end(NodeEnd::Failed(PipeWireError::Stream(error)));
        }
    }

    /// Hands over the frame in `data`, a buffer's planes, cropped by
    /// `crop`, and says what the stream does next.
    fn hand_over(&self, data: &[Data], crop: Option<Region>) -> AfterEvent {
        let Some(format) = self.format.get() else {
            return AfterEvent::GoOn;
        };
        let frame = match data {
            [] => None,
            [only] => Plane::of(only).map(|only| frame_of(format, crop, &[only])),
            [first, second, ..] => Plane::of(first)
                .zip(Plane::of(second))
                .map(|(first, second)| frame_of(format, crop, &[first, second])),
        };
        let Some(frame) = frame else {
            return AfterEvent::GoOn;
        };
        match frame {
            Ok(frame) => {
                self.is_readable.set(true);
                (self.on_event.borrow_mut())(NodeEvent::Frame(frame))
            }
            Err(NoFrame::Empty) => AfterEvent::GoOn,
            Err(NoFrame::NotReadable) => {
                let was_readable = self.is_readable.replace(false);
                match format.storage {
                    Storage::Gpu { modifier: _ } => {
                        if was_readable {
                            tracing::info!(
                                "a GPU buffer of the node's holds its picture away from its corner: buffers are taken in memory"
                            );
                        }
                        AfterEvent::TakeMemoryBuffers
                    }
                    Storage::Memory => {
                        if was_readable {
                            tracing::warn!("a buffer of the node's ends before the picture it describes");
                        }
                        AfterEvent::GoOn
                    }
                }
            }
        }
    }
}

/// `params` as `PipeWire` carries them.
fn pods_of(params: &[Object]) -> io::Result<Vec<PodBuf>> {
    params
        .iter()
        .map(|param| PodBuf::new(&Value::Object(param.clone())))
        .collect()
}

/// Sets `params` on `stream`.
///
/// # Errors
///
/// `PipeWire`'s own error, as text.
fn update_params(stream: &Stream<Input>, params: &[Object]) -> Result<(), String> {
    let pods = pods_of(params).map_err(|error| error.to_string())?;
    let pods = pods.iter().map(|pod| &**pod).collect::<Vec<_>>();
    stream.update_params(&pods).map_err(|error| error.to_string())
}

/// A stream connected to a node, on the thread that owns it.
struct Connected<OnEvent> {
    /// The loop the stream's callbacks run on.
    main_loop: MainLoopRc,
    /// The stream.
    stream: InputStream,
    /// What its callbacks share.
    shared: Rc<Shared<OnEvent>>,
    /// Hears of errors on the connection.
    _connection: Listener,
    /// Hears of the stream's states, formats and buffers.
    _listener: StreamListener<Input>,
}

impl<OnEvent> Connected<OnEvent>
where
    OnEvent: FnMut(NodeEvent<'_>) -> AfterEvent + 'static,
{
    /// Connects a stream to `node` at `remote` with `offer`.
    fn new(remote: Remote, node: u32, offer: Offer, on_event: OnEvent) -> Result<Self, PipeWireError> {
        let main_loop = MainLoopRc::new(None).map_err(|error| not_connected(&error))?;
        let core = remote.connect(&main_loop)?;
        let properties = match offer.asked {
            Asked::Screen(_) => properties! {
                *keys::MEDIA_TYPE => "Video",
                *keys::MEDIA_CATEGORY => "Capture",
            },
            Asked::Camera { width: _, height: _ } => properties! {
                *keys::MEDIA_TYPE => "Video",
                *keys::MEDIA_CATEGORY => "Capture",
                *keys::MEDIA_ROLE => "Camera",
            },
        };
        let stream = InputStream::new(core.clone(), "loaf-video", properties).map_err(|error| not_connected(&error))?;
        let formats = offer.formats();
        let shared = Rc::new(Shared {
            on_event: RefCell::new(on_event),
            offer: RefCell::new(offer),
            format: Cell::new(None),
            has_ended: Cell::new(false),
            is_readable: Cell::new(true),
        });
        let connection = core
            .add_listener_local()
            .error({
                let shared = Rc::clone(&shared);
                move |object, _sequence, code, message| {
                    // An error on the stream's own object comes as its state.
                    if object == CONNECTION {
                        shared.end(end_of_connection(code, message));
                    }
                }
            })
            .register();
        let listener = stream
            .add_listener_local()
            .state_changed({
                let shared = Rc::clone(&shared);
                move |_, old, new| {
                    if let Some(end) = end_of(&old, &new) {
                        shared.end(end);
                    }
                }
            })
            .param_changed({
                let shared = Rc::clone(&shared);
                move |stream, id, param| {
                    if id == ParamType::Format {
                        shared.take_format(stream, param);
                    }
                }
            })
            .process({
                let shared = Rc::clone(&shared);
                move |process| {
                    // The newest buffer is the frame; older ones go back.
                    let mut newest = None;
                    while let Some(buffer) = process.dequeue_buffer() {
                        newest = Some(buffer);
                    }
                    let Some(buffer) = newest else {
                        return;
                    };
                    let after = shared.hand_over(buffer.datas(), buffer.crop());
                    // The buffer goes back before the stream is changed.
                    drop(buffer);
                    // Asked once: frames in GPU buffers may still be on their way.
                    let takes_gpu_buffers =
                        matches!(shared.offer.borrow().asked, Asked::Screen(Buffers::Gpu { modifiers: _ }));
                    if after == AfterEvent::TakeMemoryBuffers && takes_gpu_buffers {
                        shared.offer.borrow_mut().asked = Asked::Screen(Buffers::Memory);
                        shared.offer_again(process);
                    }
                }
            })
            .register();
        let pods = pods_of(&formats).map_err(|error| PipeWireError::NotConnected(error.to_string()))?;
        let pods = pods.iter().map(|pod| &**pod).collect::<Vec<_>>();
        stream
            .connect(Connect {
                id: Some(node),
                flags: StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
                params: &pods,
            })
            .map_err(|error| not_connected(&error))?;
        Ok(Self {
            main_loop,
            stream,
            shared,
            _connection: connection,
            _listener: listener,
        })
    }

    /// Runs the stream until [`Command::Stop`] comes over `commands`.
    fn run(self, commands: Receiver<Command>) {
        let (main_loop, stream, shared) = (self.main_loop.clone(), self.stream.clone(), Rc::clone(&self.shared));
        let _attached = commands.attach(self.main_loop.loop_(), move |command| match command {
            Command::SetFrameRate(frames_a_second) => {
                shared.offer.borrow_mut().frames_a_second = frames_a_second;
                shared.offer_again(&stream);
            }
            Command::Stop => {
                // What the stream reports as it is taken down isn't an end.
                shared.has_ended.set(true);
                main_loop.quit();
            }
        });
        self.main_loop.run();
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs::File;
    use std::os::fd::AsFd as _;

    use kodecs_pipewire::spa::utils::{Id, Point};

    use super::*;

    /// DRM's name for a layout the driver chose and doesn't say.
    const UNNAMED: u64 = 0x00ff_ffff_ffff_ffff;

    /// An offer of a screen's pictures in `buffers` at up to 30 frames a
    /// second.
    fn offer(buffers: Buffers) -> Offer {
        Offer {
            asked: Asked::Screen(buffers),
            frames_a_second: 30,
        }
    }

    /// An offer of a camera's pictures, 1280 by 720 at 30 frames a second.
    fn camera_offer() -> Offer {
        Offer {
            asked: Asked::Camera {
                width: 1280,
                height: 720,
            },
            frames_a_second: 30,
        }
    }

    /// BT.601 in limited range.
    const BT601_LIMITED: Colour = Colour::new(Matrix::Bt601, Range::Limited);

    /// A camera's format of `width` by `height` in memory.
    fn camera_format(layout: Layout, width: u32, height: u32) -> Format {
        Format {
            layout,
            size: Size::new(width, height).unwrap(),
            storage: Storage::Memory,
        }
    }

    /// The value of `format`'s property `key`.
    fn property(format: &Object, key: FormatProperties) -> Option<&Property> {
        format.properties.iter().find(|property| property.key == key.as_raw())
    }

    /// A format of 8 by 4 pixels of `layout` in `storage`.
    fn format(layout: RgbLayout, storage: Storage) -> Format {
        Format {
            layout: Layout::Rgb(layout),
            size: Size::new(8, 4).unwrap(),
            storage,
        }
    }

    /// A plane of `bytes` in memory, its rows `stride` apart.
    fn in_memory(bytes: &[u8], stride: i32) -> Plane<'_> {
        Plane {
            fd: None,
            bytes: Some(bytes),
            offset: 0,
            stride,
            filled: u32::try_from(bytes.len()).unwrap(),
            is_corrupted: false,
        }
    }

    /// A crop of `width` by `height` whose corner is `x` and `y` in.
    const fn crop(x: i32, y: i32, width: u32, height: u32) -> Region {
        Region {
            position: Point { x, y },
            size: Rectangle { width, height },
        }
    }

    #[test]
    fn a_gpu_offer_lists_the_modifiers_and_a_memory_offer_follows_it() {
        let formats = offer(Buffers::Gpu {
            modifiers: vec![UNNAMED, 0],
        })
        .formats();

        assert_eq!(formats.len(), 8);
        for (index, format) in formats.iter().enumerate() {
            let modifier = property(format, FormatProperties::VideoModifier);
            if index < 4 {
                let modifier = modifier.unwrap();
                assert_eq!(modifier.flags, PropertyFlags::MANDATORY | PropertyFlags::DONT_FIXATE);
                assert_eq!(
                    modifier.value,
                    Value::Choice(ChoiceValue::Long(Choice(
                        ChoiceFlags::empty(),
                        ChoiceEnum::Enum {
                            default: 0x00ff_ffff_ffff_ffff,
                            alternatives: vec![0x00ff_ffff_ffff_ffff, 0],
                        },
                    )))
                );
            } else {
                assert!(modifier.is_none(), "format {index} is offered in memory");
            }
        }
    }

    #[test]
    fn an_offer_of_memory_buffers_names_no_modifier() {
        let formats = offer(Buffers::Memory).formats();

        assert_eq!(formats.len(), 4);
        assert!(
            formats
                .iter()
                .all(|format| property(format, FormatProperties::VideoModifier).is_none())
        );
    }

    #[test]
    fn the_offer_carries_the_largest_frame_rate() {
        let offer = Offer {
            asked: Asked::Screen(Buffers::Memory),
            frames_a_second: 60,
        };

        for format in offer.formats() {
            assert_eq!(
                property(&format, FormatProperties::VideoMaxFramerate).unwrap().value,
                Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction { num: 60, denom: 1 },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction { num: 60, denom: 1 },
                    },
                )))
            );
        }
    }

    #[test]
    fn every_offered_format_is_one_pipewire_carries() {
        let formats = offer(Buffers::Gpu {
            modifiers: vec![UNNAMED, 0],
        })
        .formats();

        for format in formats {
            let pod = PodBuf::new(&Value::Object(format)).unwrap();
            let mut info = VideoInfoRaw::new();
            info.parse(&pod).unwrap();
            assert!(RgbLayout::of(info.format()).is_some());
        }
    }

    #[test]
    fn a_stream_that_errors_ends_as_failed_with_its_text() {
        assert_eq!(
            end_of(
                &StreamState::Streaming,
                &StreamState::Error("no more input formats".to_owned())
            ),
            Some(NodeEnd::Failed(PipeWireError::Stream(
                "no more input formats".to_owned()
            )))
        );
    }

    #[test]
    fn a_stream_that_unconnects_with_no_error_ends_as_finished() {
        assert_eq!(
            end_of(&StreamState::Streaming, &StreamState::Unconnected),
            Some(NodeEnd::Finished)
        );
        assert_eq!(
            end_of(&StreamState::Paused, &StreamState::Unconnected),
            Some(NodeEnd::Finished)
        );
    }

    #[test]
    fn a_stream_that_pauses_or_has_yet_to_connect_does_not_end() {
        assert_eq!(end_of(&StreamState::Streaming, &StreamState::Paused), None);
        assert_eq!(end_of(&StreamState::Connecting, &StreamState::Paused), None);
        assert_eq!(end_of(&StreamState::Connecting, &StreamState::Unconnected), None);
    }

    #[test]
    fn a_connection_closed_from_the_far_side_is_finished_and_any_other_error_failed() {
        assert_eq!(end_of_connection(-libc::EPIPE, "connection error"), NodeEnd::Finished);
        assert_eq!(
            end_of_connection(-libc::ENOMEM, "no memory"),
            NodeEnd::Failed(PipeWireError::Stream("no memory".to_owned()))
        );
    }

    #[test]
    fn a_frame_is_cropped_to_its_crop_region() {
        // 8 by 4 pixels, 40 bytes a row; each byte says which row it is in.
        let bytes = (0..4_u8).flat_map(|row| [row; 40]).collect::<Vec<_>>();

        let frame = frame_of(
            format(RgbLayout::Bgrx, Storage::Memory),
            Some(crop(2, 1, 4, 2)),
            &[in_memory(&bytes, 40)],
        )
        .unwrap();

        let NodeFrame::Memory {
            layout,
            size,
            stride,
            pixels,
        } = frame
        else {
            panic!("expected a frame in memory");
        };
        assert_eq!((layout, size, stride), (RgbLayout::Bgrx, Size::new(4, 2).unwrap(), 40));
        // From the third pixel of the second row to the end of the crop's
        // last row: one stride and 4 pixels.
        assert_eq!(pixels.len(), 40 + 16);
        assert_eq!((pixels.first(), pixels.last()), (Some(&1), Some(&2)));
    }

    #[test]
    fn a_crop_that_reaches_outside_the_picture_is_left_out() {
        let size = Size::new(8, 4).unwrap();

        assert_eq!(visible_part(size, Some(crop(6, 0, 4, 2))), (0, 0, size));
        assert_eq!(visible_part(size, Some(crop(-1, 0, 4, 2))), (0, 0, size));
        assert_eq!(visible_part(size, Some(crop(0, 0, 0, 0))), (0, 0, size));
    }

    #[test]
    fn a_buffer_with_no_data_is_skipped() {
        let memory = format(RgbLayout::Bgrx, Storage::Memory);
        let bytes = [0; 160];
        let empty = Plane {
            filled: 0,
            ..in_memory(&bytes, 40)
        };
        let corrupted = Plane {
            is_corrupted: true,
            ..in_memory(&bytes, 40)
        };

        assert_eq!(frame_of(memory, None, &[empty]).unwrap_err(), NoFrame::Empty);
        assert_eq!(frame_of(memory, None, &[corrupted]).unwrap_err(), NoFrame::Empty);
    }

    #[test]
    fn a_buffer_shorter_than_its_picture_gives_no_frame() {
        let bytes = [0; 100];

        assert_eq!(
            frame_of(format(RgbLayout::Bgrx, Storage::Memory), None, &[in_memory(&bytes, 40)]).unwrap_err(),
            NoFrame::NotReadable
        );
    }

    #[test]
    fn a_new_format_gives_frames_of_the_new_size() {
        let bytes = [0; 4 * 16 * 8];
        let mut info = VideoInfoRaw::new();
        info.set_format(VideoFormat::RGBA);
        info.set_size(Rectangle { width: 8, height: 4 });
        let first = Format::of(info).unwrap();
        info.set_size(Rectangle { width: 16, height: 8 });
        let second = Format::of(info).unwrap();

        let sizes = [first, second].map(|format| match frame_of(format, None, &[in_memory(&bytes, 64)]) {
            Ok(NodeFrame::Memory {
                layout,
                size,
                stride: _,
                pixels: _,
            }) => (layout, size.width(), size.height()),
            other => panic!("expected a frame in memory, got {other:?}"),
        });

        assert_eq!(sizes, [(RgbLayout::Rgba, 8, 4), (RgbLayout::Rgba, 16, 8)]);
    }

    #[test]
    fn a_gpu_buffer_is_handed_on_with_its_layout_and_plane() {
        let buffer = File::open("/dev/null").unwrap();
        let plane = Plane {
            fd: Some(buffer.as_fd()),
            bytes: None,
            offset: 64,
            stride: 48,
            // A GPU buffer says nothing of how much it holds.
            filled: 0,
            is_corrupted: false,
        };
        let on_gpu = format(RgbLayout::Bgrx, Storage::Gpu { modifier: UNNAMED });

        let frame = frame_of(on_gpu, Some(crop(0, 0, 6, 4)), &[plane]).unwrap();

        let NodeFrame::Gpu(picture) = frame else {
            panic!("expected a frame on the GPU");
        };
        assert_eq!(picture.size(), Size::new(6, 4).unwrap());
    }

    #[test]
    fn a_gpu_buffer_cropped_from_inside_cannot_be_read() {
        let buffer = File::open("/dev/null").unwrap();
        let plane = Plane {
            fd: Some(buffer.as_fd()),
            bytes: None,
            offset: 0,
            stride: 32,
            filled: 0,
            is_corrupted: false,
        };

        assert_eq!(
            frame_of(
                format(RgbLayout::Bgrx, Storage::Gpu { modifier: 0 }),
                Some(crop(2, 1, 4, 2)),
                &[plane],
            )
            .unwrap_err(),
            NoFrame::NotReadable
        );
    }

    #[test]
    fn a_camera_offer_names_nv12_then_yuy2_in_memory() {
        let formats = camera_offer().formats();

        let named = formats
            .iter()
            .map(|format| property(format, FormatProperties::VideoFormat).unwrap().value.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            named,
            [VideoFormat::NV12, VideoFormat::YUY2].map(|format| Value::Id(Id(format.as_raw())))
        );
        for format in &formats {
            assert!(property(format, FormatProperties::VideoModifier).is_none());
            assert_eq!(
                property(format, FormatProperties::VideoFramerate).unwrap().value,
                Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction { num: 30, denom: 1 },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction { num: 30, denom: 1 },
                    },
                )))
            );
        }
    }

    #[test]
    fn nv12_in_one_buffer_is_a_frame_of_both_planes() {
        // Two rows of luma and one of chroma, each eight bytes apart.
        let bytes: Vec<u8> = (0..24).collect();
        let format = camera_format(Layout::Nv12(BT601_LIMITED), 4, 2);

        let frame = frame_of(format, None, &[in_memory(&bytes, 8)]).unwrap();

        match frame {
            NodeFrame::Nv12 {
                size,
                colour,
                luma_stride,
                chroma_stride,
                luma,
                chroma,
            } => {
                assert_eq!((size.width(), size.height(), colour), (4, 2, BT601_LIMITED));
                assert_eq!((luma_stride, chroma_stride), (8, 8));
                assert_eq!(luma, &bytes[..12]);
                assert_eq!(chroma, &bytes[16..20]);
            }
            other => panic!("expected NV12, got {other:?}"),
        }
    }

    #[test]
    fn nv12_in_two_buffers_is_a_frame_of_both_planes() {
        let (luma_bytes, chroma_bytes) = ([1_u8; 16], [2_u8; 6]);
        let format = camera_format(Layout::Nv12(BT601_LIMITED), 4, 2);

        let frame = frame_of(format, None, &[in_memory(&luma_bytes, 8), in_memory(&chroma_bytes, 6)]).unwrap();

        match frame {
            NodeFrame::Nv12 {
                luma_stride,
                chroma_stride,
                luma,
                chroma,
                ..
            } => {
                assert_eq!((luma_stride, chroma_stride), (8, 6));
                assert_eq!((luma, chroma), (&[1_u8; 12][..], &[2_u8; 4][..]));
            }
            other => panic!("expected NV12, got {other:?}"),
        }
    }

    #[test]
    fn an_odd_sized_nv12_picture_has_chroma_for_its_last_row_and_column() {
        // Three rows of luma, then two of chroma, four bytes apart.
        let bytes = [0_u8; 20];
        let format = camera_format(Layout::Nv12(BT601_LIMITED), 3, 3);

        let frame = frame_of(format, None, &[in_memory(&bytes, 4)]).unwrap();

        match frame {
            NodeFrame::Nv12 { luma, chroma, .. } => assert_eq!((luma.len(), chroma.len()), (4 * 2 + 3, 4 + 4)),
            other => panic!("expected NV12, got {other:?}"),
        }
    }

    #[test]
    fn a_yuy2_buffer_is_a_frame_of_its_rows() {
        let bytes = [0_u8; 20];
        let format = camera_format(Layout::Yuy2(BT601_LIMITED), 4, 2);

        let frame = frame_of(format, None, &[in_memory(&bytes, 10)]).unwrap();

        match frame {
            NodeFrame::Yuy2 {
                size,
                colour,
                stride,
                pixels,
            } => {
                assert_eq!((size.width(), size.height(), colour, stride), (4, 2, BT601_LIMITED, 10));
                assert_eq!(pixels.len(), 10 + 8);
            }
            other => panic!("expected YUY2, got {other:?}"),
        }
    }

    #[test]
    fn a_camera_buffer_shorter_than_its_picture_gives_no_frame() {
        let bytes = [0_u8; 17];

        for layout in [Layout::Nv12(BT601_LIMITED), Layout::Yuy2(BT601_LIMITED)] {
            assert_eq!(
                frame_of(camera_format(layout, 4, 2), None, &[in_memory(&bytes, 10)]).unwrap_err(),
                NoFrame::NotReadable
            );
        }
    }

    #[test]
    fn a_camera_format_states_its_colour_and_bt601_limited_when_it_says_none() {
        let mut info = VideoInfoRaw::new();
        info.set_format(VideoFormat::NV12);
        info.set_size(Rectangle { width: 4, height: 2 });
        let unstated = Format::of(info).unwrap();
        info.set_format(VideoFormat::YUY2);
        info.set_color_matrix(VideoColorMatrix::BT709);
        info.set_color_range(VideoColorRange::Full);
        let stated = Format::of(info).unwrap();

        assert_eq!(unstated.layout, Layout::Nv12(BT601_LIMITED));
        assert_eq!(stated.layout, Layout::Yuy2(Colour::new(Matrix::Bt709, Range::Full)));
    }
}
