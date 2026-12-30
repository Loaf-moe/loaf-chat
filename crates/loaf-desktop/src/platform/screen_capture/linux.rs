//! Screen capture on a Linux desktop: the desktop's own picker through the
//! `ScreenCast` portal, the picked content's frames from its `PipeWire`
//! node, and the sound every other app plays.

mod picture;
mod portal;
mod sound;

use alloc::sync::Arc;
use core::future;
use std::os::fd::OwnedFd;
use std::sync::{Mutex, PoisonError};

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use gpui::{SurfaceSource, VideoRotation, VideoStream, YuvMatrix, YuvRange};
use loaf_codecs::{CapturedPicture, Size};
use loaf_core::calls::{PipeWireStep, ScreenSharing, ShareError, ShareQuality};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use self::picture::{NotMade, PictureMaker};
use self::portal::{NotPicked, Picked, PortalSession};
use self::sound::{NoSound, ShareSound};
use super::{CaptureEnd, CaptureEvent};
use crate::platform::pipewire_video::{AfterEvent, Buffers, NodeEnd, NodeEvent, NodeFrame, NodeVideo, PipeWireError};
use crate::platform::pixels::{GpuPixels, Nv12Pixels};
use crate::ui::video::VideoFeed;

/// Whether this system's screen can be shared.
pub const SCREEN_SHARING: ScreenSharing = ScreenSharing::Available;

/// The sample rate a capture's sound is reported at.
pub const SOUND_RATE: u32 = 48_000;
/// The channels a capture's sound is reported in.
pub const SOUND_CHANNELS: u32 = 2;

/// One frame of the shared content: NV12 at the size it is sent at, in a
/// GPU buffer where the GPU made it and in memory otherwise.
pub struct ScreenFrame {
    /// The picture.
    picture: CapturedPicture,
    /// The stream of frames it is one of, as GPUI draws them.
    stream: Arc<VideoStream>,
}

impl ScreenFrame {
    /// The frame as GPUI draws it on `feed`, its pixels shared with it. A
    /// picture in a GPU buffer is drawn from that buffer where the feed's
    /// window draws GPU buffers, and read back into memory where it
    /// doesn't. `None` for a frame GPUI can't draw.
    #[must_use]
    pub fn surface_on(&self, feed: &VideoFeed) -> Option<SurfaceSource> {
        let in_memory = match &self.picture {
            CapturedPicture::Nv12(picture) => picture.clone(),
            CapturedPicture::GpuNv12(picture) if feed.is_drawn_from_gpu_buffers() => {
                let pixels = Arc::new(GpuPixels::new(picture.clone(), feed.gpu_buffers()));
                let frame =
                    self.stream
                        .gpu_nv12_frame(pixels, YuvMatrix::default(), YuvRange::default(), VideoRotation::None);
                return frame.ok().map(SurfaceSource::from);
            }
            CapturedPicture::GpuNv12(picture) => picture.download().ok()?,
        };
        let frame = self.stream.nv12_frame(
            Arc::new(Nv12Pixels::from(in_memory)),
            YuvMatrix::default(),
            YuvRange::default(),
            VideoRotation::None,
        );
        frame.ok().map(SurfaceSource::from)
    }

    /// The frame's picture as an encoder takes it.
    #[must_use]
    pub fn into_picture(self) -> CapturedPicture {
        self.picture
    }
}

/// What the capture is asked from outside.
enum Command {
    /// Show the picker again.
    PickAgain,
    /// Capture at this quality from here on.
    SetQuality(ShareQuality),
}

/// A screen or window being picked or captured. Dropping it stops the
/// capture.
pub struct ScreenCapture {
    /// Reaches the task that runs the capture, which ends without it.
    commands: UnboundedSender<Command>,
}

impl ScreenCapture {
    /// Shows the desktop's picker and captures what the person picks at
    /// `quality`, with the cursor and with the sound every other app
    /// plays. `on_event` gets [`CaptureEvent::Sized`] once the first frame
    /// is made and whenever the size changes, then frames and sound, and
    /// [`CaptureEvent::Ended`] once. Needs a Tokio runtime.
    pub fn pick(
        quality: ShareQuality,
        on_event: impl for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync + 'static,
    ) -> Self {
        let (commands, asked) = unbounded_channel();
        tokio::spawn(capture(Desktop, quality, Arc::new(on_event), asked));
        Self { commands }
    }

    /// Shows the picker again; what is picked replaces the content and the
    /// capture goes on. A picker closed with nothing picked changes
    /// nothing.
    pub fn pick_again(&self) {
        // A capture that ended picks nothing.
        drop(self.commands.send(Command::PickAgain));
    }

    /// Captures at `quality` from here on.
    pub fn set_quality(&self, quality: ShareQuality) {
        drop(self.commands.send(Command::SetQuality(quality)));
    }

    /// Stops the capture.
    pub fn stop(self) {
        drop(self);
    }
}

/// Where the capture's events go.
type OnEvent = Arc<dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync>;

/// What takes the other apps' sound, 10 ms at a time.
type OnSound = Box<dyn FnMut(&[i16]) + Send>;

/// What takes a node's events, on the thread they arrive on.
type OnNodeEvent = Box<dyn FnMut(NodeEvent<'_>) -> AfterEvent>;

/// What a capture runs on: the desktop's picker, a `PipeWire` node's frames
/// and the sound of the other apps.
trait Source: Send + Sync + 'static {
    /// The picker's session; dropping it ends the desktop's capture.
    type Session: Send;
    /// A node's frames; dropping it disconnects from the node.
    type Video: Send;
    /// The other apps' sound; dropping it stops capturing it.
    type Sound: Send;

    /// Shows the picker and has the desktop capture what is picked.
    fn pick(&self) -> BoxFuture<'static, Result<Picked<Self::Session>, NotPicked>>;

    /// Resolves once the desktop closed `session`.
    fn closed<'session>(&self, session: &'session mut Self::Session) -> BoxFuture<'session, ()>;

    /// Takes the frames of `node` over `remote`, at up to
    /// `frames_a_second`. `make_on_event` runs on the thread they arrive
    /// on: it gives the buffers to ask for and what takes the frames.
    fn start_video(
        &self,
        remote: OwnedFd,
        node: u32,
        frames_a_second: u32,
        make_on_event: Box<dyn FnOnce() -> (Buffers, OnNodeEvent) + Send>,
    ) -> Result<Self::Video, PipeWireError>;

    /// Takes up to `frames_a_second` of `video` from here on.
    fn set_frame_rate(&self, video: &Self::Video, frames_a_second: u32);

    /// Captures the other apps' sound into `on_sound`, 10 ms at a time.
    fn start_sound(&self, on_sound: OnSound) -> Result<Self::Sound, NoSound>;
}

/// The desktop this runs on: its portal, and `PipeWire`.
struct Desktop;

impl Source for Desktop {
    type Session = PortalSession;
    type Video = NodeVideo;
    type Sound = ShareSound;

    fn pick(&self) -> BoxFuture<'static, Result<Picked, NotPicked>> {
        portal::pick().boxed()
    }

    fn closed<'session>(&self, session: &'session mut PortalSession) -> BoxFuture<'session, ()> {
        session.closed().boxed()
    }

    fn start_video(
        &self,
        remote: OwnedFd,
        node: u32,
        frames_a_second: u32,
        make_on_event: Box<dyn FnOnce() -> (Buffers, OnNodeEvent) + Send>,
    ) -> Result<NodeVideo, PipeWireError> {
        NodeVideo::start(remote, node, frames_a_second, make_on_event)
    }

    fn set_frame_rate(&self, video: &NodeVideo, frames_a_second: u32) {
        video.set_frame_rate(frames_a_second);
    }

    fn start_sound(&self, on_sound: OnSound) -> Result<ShareSound, NoSound> {
        ShareSound::start(on_sound)
    }
}

/// The quality a capture runs at, read by the thread that makes its
/// pictures.
#[derive(Clone)]
struct Quality(Arc<Mutex<ShareQuality>>);

impl Quality {
    /// The quality now; a lock poisoned by a panic still holds it.
    fn get(&self) -> ShareQuality {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the quality.
    fn set(&self, quality: ShareQuality) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = quality;
    }

    /// The most frames a second the quality allows.
    fn frames_a_second(&self) -> u32 {
        u32::from(self.get().frame_rate.frames_a_second())
    }
}

/// What was picked, being captured.
struct Running<Session, Video> {
    /// The picker's session.
    session: Session,
    /// The content's frames.
    video: Video,
    /// Gets why the frames ended, when they do.
    ends: UnboundedReceiver<NodeEnd>,
}

/// Makes a node's frames into the capture's events, on the thread they
/// arrive on.
struct Frames {
    /// Makes each frame into a picture.
    maker: PictureMaker,
    /// The quality the pictures are made at.
    quality: Quality,
    /// Where the events go.
    on_event: OnEvent,
    /// The stream the frames are drawn as.
    stream: Arc<VideoStream>,
    /// The size of the last picture, once there was one.
    size: Option<Size>,
    /// Whether the last frame gave a picture; one that doesn't is logged
    /// once for a run of them.
    is_making: bool,
}

impl Frames {
    /// Makes `frame` into a picture and reports it, after its size when
    /// that is new.
    fn take(&mut self, frame: NodeFrame<'_>) -> AfterEvent {
        match self.maker.make(frame, self.quality.get().resolution) {
            Ok(picture) => {
                self.is_making = true;
                if let Some(size) = picture.size().filter(|size| self.size != Some(*size)) {
                    self.size = Some(size);
                    (self.on_event)(CaptureEvent::Sized {
                        width: size.width(),
                        height: size.height(),
                    });
                }
                (self.on_event)(CaptureEvent::Frame(ScreenFrame {
                    picture,
                    stream: Arc::clone(&self.stream),
                }));
                AfterEvent::GoOn
            }
            Err(NotMade::TakeMemoryBuffers) => AfterEvent::TakeMemoryBuffers,
            Err(NotMade::NotAPicture) => {
                if self.is_making {
                    tracing::warn!("a frame of the shared screen is shorter than its picture");
                }
                self.is_making = false;
                AfterEvent::GoOn
            }
        }
    }
}

/// Starts taking the frames of what was `picked` from `source`.
fn start<Desk>(
    source: &Desk,
    picked: Picked<Desk::Session>,
    quality: &Quality,
    on_event: &OnEvent,
    stream: &Arc<VideoStream>,
) -> Result<Running<Desk::Session, Desk::Video>, ShareError>
where
    Desk: Source,
{
    let (report_end, ends) = unbounded_channel();
    let (made_at, on_event, stream) = (quality.clone(), Arc::clone(on_event), Arc::clone(stream));
    let make_on_event = move || -> (Buffers, OnNodeEvent) {
        let maker = PictureMaker::open();
        let buffers = maker.wanted_buffers();
        let mut frames = Frames {
            maker,
            quality: made_at,
            on_event,
            stream,
            size: None,
            is_making: true,
        };
        let on_node_event: OnNodeEvent = Box::new(move |event| match event {
            NodeEvent::Frame(frame) => frames.take(frame),
            NodeEvent::Ended(end) => {
                // The capture may be over by now.
                drop(report_end.send(end));
                AfterEvent::GoOn
            }
        });
        (buffers, on_node_event)
    };
    let video = source.start_video(
        picked.remote,
        picked.node,
        quality.frames_a_second(),
        Box::new(make_on_event),
    )?;
    Ok(Running {
        session: picked.session,
        video,
        ends,
    })
}

/// What `future` resolves with, or nothing ever when there is none.
async fn resolved<Output>(future: Option<&mut BoxFuture<'_, Output>>) -> Output {
    match future {
        Some(future) => future.await,
        None => future::pending().await,
    }
}

/// Why the frames that report to `ends` are over; a stream that ended
/// without saying why is finished.
async fn ended(ends: Option<&mut UnboundedReceiver<NodeEnd>>) -> NodeEnd {
    match ends {
        Some(ends) => ends.recv().await.unwrap_or(NodeEnd::Finished),
        None => future::pending().await,
    }
}

/// What a capture takes in next.
enum Next<Session> {
    /// What it is asked from outside; `None` once nothing can ask.
    Asked(Option<Command>),
    /// How a pick ended.
    Picked(Result<Picked<Session>, NotPicked>),
    /// The desktop closed the session.
    SessionClosed,
    /// The frames ended.
    VideoEnded(NodeEnd),
}

/// Runs a capture on `source` at `quality` until it ends or `commands`
/// closes: shows the picker, takes the frames of what is picked and the
/// other apps' sound, and reports to `on_event`. A second pick replaces
/// the first once its frames are taken; a second picker that is closed or
/// fails leaves the capture as it was.
async fn capture<Desk>(source: Desk, quality: ShareQuality, on_event: OnEvent, mut commands: UnboundedReceiver<Command>)
where
    Desk: Source,
{
    let quality = Quality(Arc::new(Mutex::new(quality)));
    let stream = Arc::new(VideoStream::new());
    let mut picking = Some(source.pick());
    let mut running: Option<Running<Desk::Session, Desk::Video>> = None;
    let mut sound = None;
    let end = loop {
        let next = {
            let (mut session, ends) = match &mut running {
                Some(running) => (Some(source.closed(&mut running.session)), Some(&mut running.ends)),
                None => (None, None),
            };
            select! {
                command = commands.recv() => Next::Asked(command),
                picked = resolved(picking.as_mut()) => Next::Picked(picked),
                () = resolved(session.as_mut()) => Next::SessionClosed,
                end = ended(ends) => Next::VideoEnded(end),
            }
        };
        match next {
            // Stopped: nothing is reported.
            Next::Asked(None) => return,
            Next::Asked(Some(Command::PickAgain)) => {
                if picking.is_none() {
                    picking = Some(source.pick());
                }
            }
            Next::Asked(Some(Command::SetQuality(new))) => {
                let frames_before = quality.frames_a_second();
                quality.set(new);
                // Another resolution alone changes nothing the desktop sends.
                if let Some(running) = &running
                    && quality.frames_a_second() != frames_before
                {
                    source.set_frame_rate(&running.video, quality.frames_a_second());
                }
            }
            Next::Picked(picked) => {
                picking = None;
                let started = picked
                    .map_err(|not_picked| match not_picked {
                        NotPicked::Cancelled => CaptureEnd::ByPerson,
                        NotPicked::Failed(error) => CaptureEnd::Failed(error),
                    })
                    .and_then(|picked| {
                        // Whether the share has sound is known before its
                        // first frame says it is captured.
                        if running.is_none() {
                            sound = start_sound(&source, &on_event);
                        }
                        start(&source, picked, &quality, &on_event, &stream).map_err(CaptureEnd::Failed)
                    });
                match (started, running.is_some()) {
                    // What was captured before goes with its session.
                    (Ok(started), _) => running = Some(started),
                    (Err(end), false) => break end,
                    // The share goes on with what it had.
                    (Err(CaptureEnd::ByPerson), true) => {}
                    (Err(CaptureEnd::Failed(error)), true) => {
                        tracing::warn!(%error, "nothing else was picked to share");
                    }
                }
            }
            Next::SessionClosed => break CaptureEnd::ByPerson,
            Next::VideoEnded(end) => break end.into(),
        }
    };
    // Nothing more comes once the end is reported.
    drop((running, sound));
    on_event(CaptureEvent::Ended(end));
}

/// Starts capturing the other apps' sound from `source` into `on_event`.
/// A share whose sound isn't captured goes on without it: `on_event` is
/// told, and the log says why.
fn start_sound<Desk>(source: &Desk, on_event: &OnEvent) -> Option<Desk::Sound>
where
    Desk: Source,
{
    let heard = Arc::clone(on_event);
    match source.start_sound(Box::new(move |samples| heard(CaptureEvent::Sound(samples)))) {
        Ok(sound) => Some(sound),
        Err(error) => {
            tracing::warn!(%error, "the screen share has no sound");
            on_event(CaptureEvent::NoSound);
            None
        }
    }
}

impl From<PipeWireError> for ShareError {
    fn from(error: PipeWireError) -> Self {
        let step = match &error {
            PipeWireError::NotLoaded(_) | PipeWireError::NotConnected(_) => PipeWireStep::Connect,
            PipeWireError::Stream(_) => PipeWireStep::Capture,
        };
        Self::PipeWire {
            step,
            text: error.to_string(),
        }
    }
}

impl From<NodeEnd> for CaptureEnd {
    /// A node that went away was closed from the desktop, by the person or
    /// with the window; a failure is `PipeWire`'s, kept whole.
    fn from(end: NodeEnd) -> Self {
        match end {
            NodeEnd::Finished => Self::ByPerson,
            NodeEnd::Failed(error) => Self::Failed(error.into()),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::collections::VecDeque;
    use core::mem;
    use core::time::Duration;
    use std::fs::File;
    use std::sync::MutexGuard;
    use std::sync::mpsc::{Sender, channel};
    use std::thread;

    use loaf_core::calls::{PortalStep, ShareFrameRate, ShareResolution};
    use tokio::sync::oneshot;
    use tokio::time::{sleep, timeout};

    use super::*;
    use crate::platform::pipewire_video::RgbLayout;

    /// How long a test waits for the capture.
    const WAIT: Duration = Duration::from_secs(5);

    /// What a fake node is told to report.
    enum Told {
        /// A frame in memory of this size.
        Frame(u32, u32),
        /// Its end.
        Ended(NodeEnd),
    }

    /// What the tests see of a fake desktop.
    #[derive(Default)]
    struct Seen {
        /// How each pick ends, in the order they are asked for.
        picks: VecDeque<oneshot::Receiver<Result<u32, NotPicked>>>,
        /// Closes each session, by its node.
        closers: Vec<(u32, oneshot::Sender<()>)>,
        /// Tells each node's stream what to report, by its node.
        nodes: Vec<(u32, Sender<Told>)>,
        /// The sessions dropped, by their node.
        sessions_dropped: Vec<u32>,
        /// The streams dropped, by their node.
        videos_dropped: Vec<u32>,
        /// The frame rates asked of each node's stream.
        frame_rates: Vec<(u32, u32)>,
        /// Whether sound is captured, and whether it was dropped.
        sound: Option<&'static str>,
    }

    /// A desktop the tests drive.
    #[derive(Clone, Default)]
    struct FakeDesktop(Arc<Mutex<Seen>>);

    impl FakeDesktop {
        /// What was seen; a lock poisoned by a panic still holds it.
        fn seen(&self) -> MutexGuard<'_, Seen> {
            self.0.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// Queues a pick, and gives what ends it.
        fn next_pick(&self) -> oneshot::Sender<Result<u32, NotPicked>> {
            let (end, ended) = oneshot::channel();
            self.seen().picks.push_back(ended);
            end
        }

        /// Tells the stream of `node` to report `told`.
        fn tell(&self, node: u32, told: Told) {
            let seen = self.seen();
            let (_, stream) = seen.nodes.iter().rev().find(|(of, _)| *of == node).unwrap();
            stream.send(told).unwrap();
        }
    }

    /// A fake session, which says when it is dropped.
    struct FakeSession {
        /// The node picked in it.
        node: u32,
        /// Resolves when the desktop closes it.
        closed: oneshot::Receiver<()>,
        /// Where its drop is noted.
        desktop: FakeDesktop,
    }

    impl Drop for FakeSession {
        fn drop(&mut self) {
            self.desktop.seen().sessions_dropped.push(self.node);
        }
    }

    /// A fake stream of frames, which says when it is dropped.
    struct FakeVideo(u32, FakeDesktop);

    impl Drop for FakeVideo {
        fn drop(&mut self) {
            self.1.seen().videos_dropped.push(self.0);
        }
    }

    /// Fake sound, which says when it is dropped.
    struct FakeSound(FakeDesktop);

    impl Drop for FakeSound {
        fn drop(&mut self) {
            self.0.seen().sound = Some("dropped");
        }
    }

    impl Source for FakeDesktop {
        type Session = FakeSession;
        type Video = FakeVideo;
        type Sound = FakeSound;

        fn pick(&self) -> BoxFuture<'static, Result<Picked<FakeSession>, NotPicked>> {
            let (ended, desktop) = (self.seen().picks.pop_front().unwrap(), self.clone());
            async move {
                let node = ended.await.unwrap()?;
                let (close, closed) = oneshot::channel();
                desktop.seen().closers.push((node, close));
                Ok(Picked {
                    session: FakeSession { node, closed, desktop },
                    remote: File::open("/dev/null").unwrap().into(),
                    node,
                })
            }
            .boxed()
        }

        fn closed<'session>(&self, session: &'session mut FakeSession) -> BoxFuture<'session, ()> {
            async move {
                if (&mut session.closed).await.is_err() {
                    future::pending::<()>().await;
                }
            }
            .boxed()
        }

        fn start_video(
            &self,
            _remote: OwnedFd,
            node: u32,
            frames_a_second: u32,
            make_on_event: Box<dyn FnOnce() -> (Buffers, OnNodeEvent) + Send>,
        ) -> Result<FakeVideo, PipeWireError> {
            if node == 0 {
                return Err(PipeWireError::NotConnected("no such node".to_owned()));
            }
            let (tell, told) = channel();
            thread::spawn(move || {
                let (_buffers, mut on_event) = make_on_event();
                for told in told {
                    match told {
                        Told::Frame(width, height) => {
                            let stride = width.checked_mul(4).unwrap();
                            let pixels = vec![128; usize::try_from(stride.checked_mul(height).unwrap()).unwrap()];
                            on_event(NodeEvent::Frame(NodeFrame::Memory {
                                layout: RgbLayout::Bgrx,
                                size: Size::new(width, height).unwrap(),
                                stride,
                                pixels: &pixels,
                            }));
                        }
                        Told::Ended(end) => drop(on_event(NodeEvent::Ended(end))),
                    }
                }
            });
            let mut seen = self.seen();
            seen.nodes.push((node, tell));
            seen.frame_rates.push((node, frames_a_second));
            Ok(FakeVideo(node, self.clone()))
        }

        fn set_frame_rate(&self, video: &FakeVideo, frames_a_second: u32) {
            self.seen().frame_rates.push((video.0, frames_a_second));
        }

        fn start_sound(&self, _on_sound: OnSound) -> Result<FakeSound, NoSound> {
            self.seen().sound = Some("captured");
            Ok(FakeSound(self.clone()))
        }
    }

    /// What a capture reported, without its pixels.
    #[derive(Debug, PartialEq, Eq)]
    enum Reported {
        /// A size.
        Sized(u32, u32),
        /// A frame.
        Frame,
        /// The end.
        Ended(CaptureEnd),
    }

    /// A capture on a fake desktop, at 30 frames a second with no limit on
    /// its size.
    struct Capturing {
        /// The desktop.
        desktop: FakeDesktop,
        /// Reaches the capture.
        commands: UnboundedSender<Command>,
        /// What the capture reported.
        reports: UnboundedReceiver<Reported>,
    }

    impl Capturing {
        /// Starts a capture whose first pick ends as `first` says.
        fn start() -> (Self, oneshot::Sender<Result<u32, NotPicked>>) {
            let desktop = FakeDesktop::default();
            let first = desktop.next_pick();
            let (commands, asked) = unbounded_channel();
            let (report, reports) = unbounded_channel();
            let on_event: OnEvent = Arc::new(move |event: CaptureEvent<'_>| {
                let reported = match event {
                    CaptureEvent::Sized { width, height } => Reported::Sized(width, height),
                    CaptureEvent::Frame(_) => Reported::Frame,
                    CaptureEvent::Sound(_) | CaptureEvent::NoSound => return,
                    CaptureEvent::Ended(end) => Reported::Ended(end),
                };
                drop(report.send(reported));
            });
            let quality = ShareQuality {
                resolution: ShareResolution::Source,
                frame_rate: ShareFrameRate::Fps30,
            };
            tokio::spawn(capture(desktop.clone(), quality, on_event, asked));
            (
                Self {
                    desktop,
                    commands,
                    reports,
                },
                first,
            )
        }

        /// The capture's next report.
        async fn next(&mut self) -> Reported {
            timeout(WAIT, self.reports.recv()).await.unwrap().unwrap()
        }

        /// Checks that the capture reports nothing for a while.
        async fn assert_quiet(&mut self) {
            timeout(Duration::from_millis(50), self.reports.recv())
                .await
                .unwrap_err();
        }

        /// Waits until `is_so` holds of what the desktop saw.
        async fn until(&self, is_so: impl Fn(&Seen) -> bool) {
            timeout(WAIT, async {
                while !is_so(&self.desktop.seen()) {
                    sleep(Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap();
        }

        /// A capture that takes the frames of node 7.
        async fn of_node_7() -> Self {
            let (capturing, first) = Self::start();
            first.send(Ok(7)).unwrap();
            capturing.until(|seen| !seen.nodes.is_empty()).await;
            capturing
        }
    }

    #[tokio::test]
    async fn a_closed_first_picker_ends_by_the_person() {
        let (mut capturing, first) = Capturing::start();

        first.send(Err(NotPicked::Cancelled)).unwrap();

        assert_eq!(capturing.next().await, Reported::Ended(CaptureEnd::ByPerson));
    }

    #[tokio::test]
    async fn a_portal_that_fails_the_first_pick_ends_with_its_error() {
        let (mut capturing, first) = Capturing::start();

        first.send(Err(NotPicked::Failed(ShareError::NoPortal))).unwrap();

        assert_eq!(
            capturing.next().await,
            Reported::Ended(CaptureEnd::Failed(ShareError::NoPortal))
        );
    }

    #[tokio::test]
    async fn a_node_that_is_not_connected_to_ends_with_pipewires_error() {
        let (mut capturing, first) = Capturing::start();

        first.send(Ok(0)).unwrap();

        assert_eq!(
            capturing.next().await,
            Reported::Ended(CaptureEnd::Failed(ShareError::PipeWire {
                step: PipeWireStep::Connect,
                text: "no such node".to_owned(),
            }))
        );
        // The session of a capture that never started is closed.
        capturing.until(|seen| seen.sessions_dropped == [0]).await;
    }

    #[tokio::test]
    async fn frames_are_reported_after_their_size_and_sound_is_captured() {
        let mut capturing = Capturing::of_node_7().await;

        capturing.desktop.tell(7, Told::Frame(16, 16));
        capturing.desktop.tell(7, Told::Frame(16, 16));
        capturing.desktop.tell(7, Told::Frame(32, 16));

        assert_eq!(capturing.next().await, Reported::Sized(16, 16));
        assert_eq!(capturing.next().await, Reported::Frame);
        assert_eq!(capturing.next().await, Reported::Frame);
        // The window was resized.
        assert_eq!(capturing.next().await, Reported::Sized(32, 16));
        assert_eq!(capturing.next().await, Reported::Frame);
        assert_eq!(capturing.desktop.seen().sound, Some("captured"));
    }

    #[tokio::test]
    async fn a_closed_second_picker_leaves_the_share_running() {
        let mut capturing = Capturing::of_node_7().await;
        let second = capturing.desktop.next_pick();
        capturing.commands.send(Command::PickAgain).unwrap();

        second.send(Err(NotPicked::Cancelled)).unwrap();

        capturing.assert_quiet().await;
        capturing.desktop.tell(7, Told::Frame(16, 16));
        assert_eq!(capturing.next().await, Reported::Sized(16, 16));
        assert_eq!(capturing.next().await, Reported::Frame);
        assert_eq!(capturing.desktop.seen().sessions_dropped, Vec::<u32>::new());
    }

    #[tokio::test]
    async fn a_second_picker_that_fails_leaves_the_share_running() {
        let mut capturing = Capturing::of_node_7().await;
        let second = capturing.desktop.next_pick();
        capturing.commands.send(Command::PickAgain).unwrap();

        let failure = ShareError::Portal {
            step: PortalStep::Pick,
            text: "the picker crashed".to_owned(),
        };
        second.send(Err(NotPicked::Failed(failure))).unwrap();

        capturing.assert_quiet().await;
        assert_eq!(capturing.desktop.seen().videos_dropped, Vec::<u32>::new());
    }

    #[tokio::test]
    async fn a_second_pick_replaces_the_node_and_closes_the_first_session() {
        let mut capturing = Capturing::of_node_7().await;
        let second = capturing.desktop.next_pick();
        capturing.commands.send(Command::PickAgain).unwrap();

        second.send(Ok(9)).unwrap();

        capturing.until(|seen| seen.sessions_dropped == [7]).await;
        assert_eq!(capturing.desktop.seen().videos_dropped, [7]);
        capturing.desktop.tell(9, Told::Frame(16, 16));
        assert_eq!(capturing.next().await, Reported::Sized(16, 16));
        assert_eq!(capturing.next().await, Reported::Frame);
        // The first node's end is nobody's any more.
        capturing.assert_quiet().await;
    }

    #[tokio::test]
    async fn a_closed_session_ends_by_the_person() {
        let mut capturing = Capturing::of_node_7().await;

        let (_, close) = capturing.desktop.seen().closers.pop().unwrap();
        close.send(()).unwrap();

        assert_eq!(capturing.next().await, Reported::Ended(CaptureEnd::ByPerson));
        let seen = capturing.desktop.seen();
        assert_eq!(
            (seen.videos_dropped.as_slice(), seen.sound),
            (&[7][..], Some("dropped"))
        );
    }

    #[tokio::test]
    async fn a_node_that_goes_away_ends_by_the_person() {
        let mut capturing = Capturing::of_node_7().await;

        capturing.desktop.tell(7, Told::Ended(NodeEnd::Finished));

        assert_eq!(capturing.next().await, Reported::Ended(CaptureEnd::ByPerson));
    }

    #[tokio::test]
    async fn a_failed_stream_ends_with_its_error() {
        let mut capturing = Capturing::of_node_7().await;

        let failure = PipeWireError::Stream("no more input formats".to_owned());
        capturing.desktop.tell(7, Told::Ended(NodeEnd::Failed(failure)));

        assert_eq!(
            capturing.next().await,
            Reported::Ended(CaptureEnd::Failed(ShareError::PipeWire {
                step: PipeWireStep::Capture,
                text: "no more input formats".to_owned(),
            }))
        );
    }

    #[tokio::test]
    async fn a_quality_change_reaches_the_stream_and_the_next_picture() {
        let mut capturing = Capturing::of_node_7().await;
        capturing.desktop.tell(7, Told::Frame(4, 1440));
        assert_eq!(capturing.next().await, Reported::Sized(4, 1440));
        assert_eq!(capturing.next().await, Reported::Frame);

        let quality = ShareQuality {
            resolution: ShareResolution::P720,
            frame_rate: ShareFrameRate::Fps60,
        };
        capturing.commands.send(Command::SetQuality(quality)).unwrap();

        capturing.until(|seen| seen.frame_rates == [(7, 30), (7, 60)]).await;
        capturing.desktop.tell(7, Told::Frame(4, 1440));
        assert_eq!(capturing.next().await, Reported::Sized(2, 720));
        assert_eq!(capturing.next().await, Reported::Frame);
    }

    #[tokio::test]
    async fn a_stopped_capture_reports_no_end_and_closes_its_session() {
        let mut capturing = Capturing::of_node_7().await;

        let (commands, _unused) = unbounded_channel();
        drop(mem::replace(&mut capturing.commands, commands));

        capturing.until(|seen| seen.sessions_dropped == [7]).await;
        capturing.assert_quiet().await;
    }
}
