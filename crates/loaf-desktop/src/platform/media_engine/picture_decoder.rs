//! One received picture's frames, decoded on a thread of their own and
//! shown on the picture's feed.

use alloc::sync::Arc;
use core::fmt::Display;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, Ordering};
use std::io;
use std::thread;

use futures_util::future::{Either, select};
use futures_util::{Stream, StreamExt as _};
use gpui::{SurfaceSource, VideoFrameError, VideoStream};
#[cfg(target_os = "linux")]
use loaf_codecs::GpuNv12Picture;
use loaf_codecs::{Codec, Decoded, DecodedPicture, Decoder, DecoderError, FrameKind, Nv12Picture, Timestamp};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

#[cfg(target_os = "macos")]
use crate::platform::pixels;
#[cfg(target_os = "linux")]
use crate::platform::pixels::GpuPixels;
use crate::platform::pixels::{I420Pixels, Nv12Pixels};
use crate::ui::video::VideoFeed;

/// The name of each thread that decodes a picture's frames.
const THREAD_NAME: &str = "picture-decoder";

/// One encoded frame of a received picture.
pub(super) trait ReceivedFrame: Send + 'static {
    /// The codec it is encoded with; `None` for one Loaf has no decoder
    /// of.
    fn codec(&self) -> Option<Codec>;

    /// Whether it is a keyframe.
    fn kind(&self) -> FrameKind;

    /// The turn that shows it upright, as its sender marked it.
    fn rotation(&self) -> gpui::VideoRotation;

    /// When it is shown.
    fn at(&self) -> Timestamp;

    /// Whether a frame it may build on was lost and no keyframe has
    /// arrived since. Its sender has been asked for a keyframe already.
    fn follows_a_gap(&self) -> bool;

    /// Its bytes, as they were received.
    fn data(&self) -> &[u8];

    /// Asks its sender for a keyframe.
    fn request_keyframe(&self);
}

/// Whether a picture's frames are wanted: it is drawn. Clones share the
/// answer, between what decides it and what decodes the frames.
#[derive(Clone, Debug)]
pub struct Wanted(Arc<AtomicBool>);

impl Wanted {
    /// Frames that are `wanted` from the start, or aren't.
    #[must_use]
    pub fn new(wanted: bool) -> Self {
        Self(Arc::new(AtomicBool::new(wanted)))
    }

    /// Whether the frames are wanted now.
    #[must_use]
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Wants the frames from now on, or stops wanting them.
    pub fn set(&self, wanted: bool) {
        self.0.store(wanted, Ordering::Relaxed);
    }
}

/// The decoder of one received picture, on a thread of its own. Dropping
/// it ends the thread after the frame it is decoding.
pub(super) struct PictureDecoder {
    /// Dropped to end the thread.
    _stop: oneshot::Sender<()>,
}

impl PictureDecoder {
    /// Decodes each of `frames` that is `wanted` and shows it on `feed`,
    /// until this is dropped or `frames` end. Needs a Tokio runtime.
    ///
    /// # Errors
    ///
    /// The system's, when it doesn't start the thread.
    pub(super) fn start<Frame>(
        frames: impl Stream<Item = Frame> + Send + Unpin + 'static,
        feed: VideoFeed,
        wanted: Wanted,
    ) -> io::Result<Self>
    where
        Frame: ReceivedFrame,
    {
        let (stop, stopped) = oneshot::channel::<()>();
        let runtime = Handle::current();
        thread::Builder::new().name(THREAD_NAME.to_owned()).spawn(move || {
            let mut drawing = Drawing::new(feed, wanted);
            let (mut frames, mut stopped) = (frames, stopped);
            runtime.block_on(async {
                while let Either::Left((Some(frame), _)) = select(pin!(frames.next()), &mut stopped).await {
                    drawing.take(&frame);
                }
            });
        })?;
        Ok(Self { _stop: stop })
    }
}

/// A decoder that is open, and the codec it decodes.
struct Open {
    /// The codec.
    codec: Codec,
    /// The decoder.
    decoder: Decoder,
}

/// One picture's frames being decoded and shown.
struct Drawing {
    /// The decoder of the codec the picture is sent in now; `None` until
    /// the first keyframe, and after a decoder that failed for good.
    open: Option<Open>,
    /// The stream of frames as GPUI draws them.
    stream: VideoStream,
    /// Where the decoded frames are shown.
    feed: VideoFeed,
    /// Whether the picture's frames are wanted.
    wanted: Wanted,
    /// Whether the last frame went without a warning: a run of failures
    /// is said once.
    is_quiet: bool,
    /// Whether the last picture the GPU decoded was read back into
    /// memory: a run of them is said once.
    #[cfg(target_os = "linux")]
    is_reading_back: bool,
}

impl Drawing {
    /// Nothing decoded yet; frames that are `wanted` will be shown on
    /// `feed`.
    fn new(feed: VideoFeed, wanted: Wanted) -> Self {
        Self {
            open: None,
            stream: VideoStream::new(),
            feed,
            wanted,
            is_quiet: true,
            #[cfg(target_os = "linux")]
            is_reading_back: false,
        }
    }

    /// The codec of the decoder that is open.
    #[cfg(test)]
    fn codec(&self) -> Option<Codec> {
        self.open.as_ref().map(|open| open.codec)
    }

    /// Decodes `frame` and shows its picture. A frame after a gap is left
    /// alone, since what it builds on is missing. A decoder is opened by a
    /// keyframe of a codec other than the open one's; a frame that can't
    /// be decoded asks its sender for a keyframe.
    fn take(&mut self, frame: &impl ReceivedFrame) {
        if !self.wanted.get() {
            // The frames that follow build on this one: the picture
            // starts again from a keyframe.
            self.open = None;
            return;
        }
        if frame.follows_a_gap() {
            return;
        }
        let Some(codec) = frame.codec() else {
            self.warn("a picture arrives in a codec with no decoder");
            return;
        };
        if self.open.as_ref().is_none_or(|open| open.codec != codec) {
            self.open = None;
            if frame.kind() == FrameKind::Delta {
                frame.request_keyframe();
                return;
            }
            match Decoder::open(codec) {
                Ok(decoder) => self.open = Some(Open { codec, decoder }),
                Err(error) => {
                    self.warn(error);
                    return;
                }
            }
        }
        let Some(open) = &mut self.open else {
            return;
        };
        match open.decoder.decode(frame.data(), frame.kind(), frame.at()) {
            Ok(Decoded::Picture(picture)) => match self.surface_of(picture, frame.rotation()) {
                Ok(surface) => {
                    self.is_quiet = true;
                    self.feed.show(surface);
                    // The picture stopped being drawn while this frame
                    // was decoded: it would be the first one shown when
                    // the picture is drawn again.
                    if !self.wanted.get() {
                        self.feed.clear();
                    }
                }
                Err(error) => self.warn(error),
            },
            Ok(Decoded::Pending) => {}
            Ok(Decoded::NeedsKeyframe) | Err(DecoderError::Malformed { codec: _ }) => frame.request_keyframe(),
            // The decoder works, and the stream's next keyframe says the
            // same of its colour.
            Err(error @ DecoderError::MatrixNotDrawn { codec: _, matrix: _ }) => self.warn(error),
            Err(error @ (DecoderError::NoDecoder { codec: _, tried: _ } | DecoderError::Failed(_))) => {
                // No backend is left; the next keyframe opens them afresh.
                self.open = None;
                self.warn(error);
                frame.request_keyframe();
            }
        }
    }

    /// `picture`, the stream's next frame, as GPUI draws it turned by
    /// `rotation`, its pixels shared.
    ///
    /// # Errors
    ///
    /// Why GPUI can't draw the picture.
    fn surface_of(
        &mut self,
        picture: DecodedPicture,
        rotation: gpui::VideoRotation,
    ) -> Result<SurfaceSource, NotDrawn> {
        match picture {
            DecodedPicture::I420(planes) => I420Pixels::frame_on(planes, &self.stream, rotation)
                .map(SurfaceSource::from)
                .map_err(NotDrawn::Planes),
            DecodedPicture::Nv12(picture) => self.nv12_surface(picture, rotation),
            #[cfg(target_os = "linux")]
            DecodedPicture::Gpu(picture) => self.gpu_surface(picture, rotation),
            #[cfg(target_os = "macos")]
            DecodedPicture::PixelBuffer(buffer) => {
                let matrix = pixels::yuv_matrix(buffer.colour().matrix);
                SurfaceSource::drawable(buffer.into(), matrix, rotation).ok_or(NotDrawn::PixelFormat)
            }
        }
    }

    /// `picture`, in memory, as the stream's next frame.
    ///
    /// # Errors
    ///
    /// [`NotDrawn::Planes`] when GPUI refuses its planes.
    fn nv12_surface(&self, picture: Nv12Picture, rotation: gpui::VideoRotation) -> Result<SurfaceSource, NotDrawn> {
        Nv12Pixels::frame_on(picture, &self.stream, rotation)
            .map(SurfaceSource::from)
            .map_err(NotDrawn::Planes)
    }

    /// `picture`, in the GPU buffer it was decoded into, as the stream's
    /// next frame: drawn from that buffer where the feed's window draws
    /// GPU buffers, and read back into memory where it doesn't or
    /// couldn't import one.
    ///
    /// # Errors
    ///
    /// [`NotDrawn::Planes`] when GPUI refuses the picture's layout, and
    /// [`NotDrawn::ReadBack`] when the buffer can't be read.
    #[cfg(target_os = "linux")]
    fn gpu_surface(
        &mut self,
        picture: GpuNv12Picture,
        rotation: gpui::VideoRotation,
    ) -> Result<SurfaceSource, NotDrawn> {
        if self.feed.is_drawn_from_gpu_buffers() {
            self.is_reading_back = false;
            return GpuPixels::frame_on(picture, self.feed.gpu_buffers(), &self.stream, rotation)
                .map(SurfaceSource::from)
                .map_err(NotDrawn::Planes);
        }
        if !self.is_reading_back {
            tracing::info!(
                "the window's renderer doesn't draw this picture's GPU buffers: they are read back into memory"
            );
        }
        self.is_reading_back = true;
        let in_memory = picture.download().map_err(NotDrawn::ReadBack)?;
        self.nv12_surface(in_memory, rotation)
    }

    /// Logs why a frame isn't drawn, once for a run of such frames.
    fn warn(&mut self, error: impl Display) {
        if self.is_quiet {
            tracing::warn!(%error, "a picture's frames can't be drawn");
        }
        self.is_quiet = false;
    }
}

/// Why a decoded picture isn't drawn.
#[derive(Debug, thiserror::Error)]
enum NotDrawn {
    /// GPUI refuses the picture's planes.
    #[error("its planes can't be drawn: {0:?}")]
    Planes(VideoFrameError),
    /// The pixel buffer is in a format GPUI doesn't draw.
    #[cfg(target_os = "macos")]
    #[error("its pixel buffer isn't in the format that is drawn")]
    PixelFormat,
    /// The picture's GPU buffer can't be read back into memory.
    #[cfg(target_os = "linux")]
    #[error("its GPU buffer can't be read: {0}")]
    ReadBack(DecoderError),
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use core::time::Duration;
    use std::time::Instant;

    use futures_util::stream;
    use gpui::{SurfaceSource, YuvMatrix, YuvRange};
    use loaf_codecs::{
        Bitrate, CapturedPicture, Codec, Colour, Encoder, EncoderConfig, FrameKind, FrameRate, I420Picture, Keyframe,
        Matrix, Nv12Picture, Plane, Range, Size, Timestamp,
    };
    use tokio::sync::mpsc::unbounded_channel;
    use tokio::time::sleep;

    use super::*;
    use crate::ui::video::VideoFeed;

    /// A frame as a test hands it over.
    #[derive(Clone)]
    struct FakeFrame {
        /// The codec it is said to be.
        codec: Option<Codec>,
        /// Whether it is a keyframe.
        kind: FrameKind,
        /// The turn that shows it upright.
        rotation: gpui::VideoRotation,
        /// Whether a frame before it was lost.
        follows_a_gap: bool,
        /// Its bytes.
        data: Vec<u8>,
        /// How many keyframes were asked for through it and its clones.
        asked: Arc<AtomicUsize>,
    }

    impl ReceivedFrame for FakeFrame {
        fn codec(&self) -> Option<Codec> {
            self.codec
        }

        fn kind(&self) -> FrameKind {
            self.kind
        }

        fn rotation(&self) -> gpui::VideoRotation {
            self.rotation
        }

        fn at(&self) -> Timestamp {
            Timestamp::from_micros(0)
        }

        fn follows_a_gap(&self) -> bool {
            self.follows_a_gap
        }

        fn data(&self) -> &[u8] {
            &self.data
        }

        fn request_keyframe(&self) {
            self.asked.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A short H.264 stream of a grey picture: a keyframe, then deltas.
    struct Sent {
        /// The stream's frames in order.
        frames: Vec<FakeFrame>,
        /// How many keyframes were asked for through any of them.
        asked: Arc<AtomicUsize>,
    }

    impl Sent {
        /// `count` frames of 64 by 64 from the crate's own encoder.
        fn new(count: usize) -> Self {
            Self::of_size(64, count)
        }

        /// `count` square frames `edge` wide from the crate's own encoder.
        fn of_size(edge: u32, count: usize) -> Self {
            let size = Size::new(edge, edge).unwrap();
            let pixels = usize::try_from(edge.strict_mul(edge)).unwrap();
            let colour = Colour::new(Matrix::Bt709, Range::Limited);
            let config = EncoderConfig::new(
                size,
                colour,
                FrameRate::new(30).unwrap(),
                Bitrate::new(300_000).unwrap(),
            );
            let mut encoder = Encoder::open(config).unwrap();
            let picture = CapturedPicture::Nv12(
                Nv12Picture::new(
                    size,
                    colour,
                    Plane::new(vec![128; pixels].into(), edge),
                    Plane::new(vec![128; pixels.div_ceil(2)].into(), edge),
                )
                .unwrap(),
            );
            let asked = Arc::new(AtomicUsize::new(0));
            let mut frames = Vec::new();
            while frames.len() < count {
                let keyframe = if frames.is_empty() {
                    Keyframe::Forced
                } else {
                    Keyframe::AsNeeded
                };
                if let Some(frame) = encoder.encode(&picture, keyframe).unwrap() {
                    frames.push(FakeFrame {
                        codec: Some(Codec::H264),
                        kind: frame.kind,
                        rotation: gpui::VideoRotation::None,
                        follows_a_gap: false,
                        data: frame.data,
                        asked: Arc::clone(&asked),
                    });
                }
            }
            Self { frames, asked }
        }

        /// The stream's frame at `index`.
        fn frame(&self, index: usize) -> FakeFrame {
            self.frames[index].clone()
        }

        /// How many keyframes were asked for.
        fn asked(&self) -> usize {
            self.asked.load(Ordering::Relaxed)
        }
    }

    /// The matrix and range `surface`, a frame in memory, is drawn with.
    fn colour_drawn(surface: &SurfaceSource) -> (YuvMatrix, YuvRange) {
        match surface {
            SurfaceSource::Frame(frame) => (frame.matrix(), frame.range()),
            #[cfg(target_os = "macos")]
            SurfaceSource::Surface(..) => panic!("expected a frame in memory"),
        }
    }

    /// The turn `surface` is drawn with.
    fn turn_of(surface: &SurfaceSource) -> gpui::VideoRotation {
        match surface {
            #[cfg(target_os = "macos")]
            SurfaceSource::Surface(_, _, rotation) => *rotation,
            SurfaceSource::Frame(frame) => frame.rotation(),
        }
    }

    #[test]
    fn an_i420_picture_with_rows_wider_than_it_is_drawn() {
        // 4 by 2, in rows of 8 and 4 as a software decoder may keep them.
        let picture = I420Picture::new(
            Size::new(4, 2).unwrap(),
            Colour::new(Matrix::Bt601, Range::Full),
            Plane::new(vec![128; 16].into(), 8),
            Plane::new(vec![128; 4].into(), 4),
            Plane::new(vec![128; 4].into(), 4),
        );
        let mut drawing = Drawing::new(VideoFeed::new(), Wanted::new(true));

        let surface = drawing.surface_of(DecodedPicture::I420(picture.unwrap()), gpui::VideoRotation::None);

        assert!(
            matches!(&surface, Ok(SurfaceSource::Frame(frame)) if matches!(frame.pixels(), gpui::VideoPixels::I420(_))),
            "{surface:?}"
        );
        // It is drawn in the colour the picture says, whatever that is.
        assert_eq!(colour_drawn(&surface.unwrap()), (YuvMatrix::Bt601, YuvRange::Full));
    }

    #[test]
    fn an_nv12_picture_in_memory_is_drawn_as_nv12() {
        let size = Size::new(4, 2).unwrap();
        let picture = Nv12Picture::new(
            size,
            Colour::new(Matrix::Bt2020, Range::Limited),
            Plane::new(vec![128; 8].into(), 4),
            Plane::new(vec![128; 4].into(), 4),
        );
        let mut drawing = Drawing::new(VideoFeed::new(), Wanted::new(true));

        let surface = drawing
            .surface_of(DecodedPicture::Nv12(picture.unwrap()), gpui::VideoRotation::None)
            .unwrap();

        assert!(
            matches!(&surface, SurfaceSource::Frame(frame) if matches!(frame.pixels(), gpui::VideoPixels::Nv12(_))),
            "{surface:?}"
        );
        assert_eq!(colour_drawn(&surface), (YuvMatrix::Bt2020, YuvRange::Limited));
    }

    /// Whether the frame `feed` shows is a picture in a GPU buffer.
    #[cfg(target_os = "linux")]
    fn shows_a_gpu_buffer(feed: &VideoFeed) -> bool {
        let Some(SurfaceSource::Frame(frame)) = feed.latest() else {
            panic!("expected a frame");
        };
        matches!(frame.pixels(), gpui::VideoPixels::Gpu(_))
    }

    /// What a window says of a GPU whose renderer draws GPU buffers.
    #[cfg(target_os = "linux")]
    fn importing_renderer() -> gpui::GpuSpecs {
        gpui::GpuSpecs {
            is_software_emulated: false,
            device_name: String::new(),
            driver_name: String::new(),
            driver_info: String::new(),
            imports_gpu_buffers: true,
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a GPU with VA-API"]
    fn a_picture_the_gpu_decoded_is_read_back_until_its_window_draws_gpu_buffers() {
        let sent = Sent::of_size(256, 1);
        let feed = VideoFeed::new();
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));

        drawing.take(&sent.frame(0));

        assert!(!shows_a_gpu_buffer(&feed));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a GPU with VA-API"]
    fn a_picture_the_gpu_decoded_is_drawn_from_its_buffer_where_the_window_draws_them() {
        let sent = Sent::of_size(256, 1);
        let feed = VideoFeed::new();
        feed.note_renderer(Some(&importing_renderer()));
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));

        drawing.take(&sent.frame(0));

        assert!(shows_a_gpu_buffer(&feed));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a GPU with VA-API"]
    fn a_picture_the_gpu_decoded_is_read_back_after_a_buffer_that_wasnt_imported() {
        let sent = Sent::of_size(256, 2);
        let feed = VideoFeed::new();
        feed.note_renderer(Some(&importing_renderer()));
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));
        drawing.take(&sent.frame(0));
        let Some(SurfaceSource::Frame(first)) = feed.latest() else {
            panic!("expected a frame");
        };
        let gpui::VideoPixels::Gpu(buffer) = first.pixels() else {
            panic!("expected a picture in a GPU buffer");
        };

        // As the renderer does when it can't import the buffer.
        buffer.mark_not_imported();
        drawing.take(&sent.frame(1));

        assert!(!shows_a_gpu_buffer(&feed));
        // Another view of the feed doesn't bring the buffers back.
        feed.note_renderer(Some(&importing_renderer()));
        assert!(!feed.is_drawn_from_gpu_buffers());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_received_stream_is_drawn() {
        let sent = Sent::new(3);
        let feed = VideoFeed::new();
        let (frames, mut received) = unbounded_channel();
        let _decoder = PictureDecoder::start(
            stream::poll_fn(move |cx| received.poll_recv(cx)),
            feed.clone(),
            Wanted::new(true),
        )
        .unwrap();

        for frame in &sent.frames {
            frames.send(frame.clone()).unwrap();
        }

        let started = Instant::now();
        while !feed.has_frame() {
            assert!(started.elapsed() < Duration::from_secs(10), "no frame was drawn");
            sleep(Duration::from_millis(5)).await;
        }
    }

    #[test]
    fn a_stream_that_starts_without_a_keyframe_asks_for_one() {
        let sent = Sent::new(2);
        let feed = VideoFeed::new();
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));

        drawing.take(&sent.frame(1));

        assert_eq!(sent.asked(), 1);
        assert!(!feed.has_frame());
    }

    #[test]
    fn a_frame_after_a_gap_is_not_drawn_until_a_keyframe_arrives() {
        let sent = Sent::new(2);
        let feed = VideoFeed::new();
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));
        drawing.take(&sent.frame(0));
        assert!(feed.has_frame());
        feed.clear();

        drawing.take(&FakeFrame {
            follows_a_gap: true,
            ..sent.frame(1)
        });
        assert!(!feed.has_frame());

        drawing.take(&sent.frame(0));
        assert!(feed.has_frame());
    }

    #[test]
    fn a_picture_that_isnt_wanted_is_not_decoded_and_starts_again_from_a_keyframe() {
        let sent = Sent::new(3);
        let feed = VideoFeed::new();
        let wanted = Wanted::new(true);
        let mut drawing = Drawing::new(feed.clone(), wanted.clone());
        drawing.take(&sent.frame(0));
        assert!(feed.has_frame());

        wanted.set(false);
        feed.clear();
        drawing.take(&sent.frame(1));
        assert!(!feed.has_frame(), "a frame that arrives late isn't shown");

        wanted.set(true);
        drawing.take(&sent.frame(2));
        assert!(!feed.has_frame(), "a frame that builds on ones not decoded isn't shown");
        assert_eq!(sent.asked(), 1);

        drawing.take(&sent.frame(0));
        assert!(feed.has_frame());
    }

    #[test]
    fn a_frame_marked_turned_is_drawn_turned() {
        let sent = Sent::new(1);
        let feed = VideoFeed::new();
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));

        drawing.take(&FakeFrame {
            rotation: gpui::VideoRotation::Quarter,
            ..sent.frame(0)
        });

        assert_eq!(feed.latest().as_ref().map(turn_of), Some(gpui::VideoRotation::Quarter));
    }

    #[test]
    fn a_codec_change_reopens_the_decoder() {
        let sent = Sent::new(1);
        let feed = VideoFeed::new();
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));
        assert_eq!(drawing.codec(), None, "nothing is opened before a frame arrives");
        drawing.take(&sent.frame(0));
        assert_eq!(drawing.codec(), Some(Codec::H264));

        drawing.take(&FakeFrame {
            codec: Some(Codec::Vp8),
            ..sent.frame(0)
        });

        assert_eq!(drawing.codec(), Some(Codec::Vp8));
    }

    #[test]
    fn garbage_from_the_network_asks_for_a_keyframe() {
        let sent = Sent::new(1);
        let feed = VideoFeed::new();
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));

        drawing.take(&FakeFrame {
            data: vec![0xA5; 300],
            ..sent.frame(0)
        });

        assert_eq!(sent.asked(), 1);
        assert!(!feed.has_frame());
    }

    #[test]
    fn a_frame_of_a_codec_with_no_decoder_is_left_alone() {
        let sent = Sent::new(1);
        let feed = VideoFeed::new();
        let mut drawing = Drawing::new(feed.clone(), Wanted::new(true));

        drawing.take(&FakeFrame {
            codec: None,
            ..sent.frame(0)
        });

        assert!(!feed.has_frame());
        assert_eq!(drawing.codec(), None);
    }
}
