//! Xorg: a monitor copied on the GPU into a pixmap whose buffer VA-API
//! encodes, only when the screen changed, with no copy through memory.

mod display;
mod grab;
mod pacing;
mod quality;
mod sizing;
mod thumbnails;
mod windows;

use alloc::sync::Arc;
use core::future::pending;
use core::mem;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io;
use std::os::fd::{AsFd as _, OwnedFd};
use std::sync::OnceLock;
use std::thread;
use std::time::Instant;

use gpui::{SurfaceSource, VideoRotation, VideoStream, YuvMatrix, YuvRange};
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_codecs::{
    Bitrate, CapturedPicture, EncodedFrame, Encoder, EncoderError, GpuNv12Picture, GpuRgbPicture, Previewer, Size,
    gpu_rgb_encoding,
};
use loaf_core::calls::{
    ScreenSharing, ShareCursor, ShareError, ShareQuality, ShareShowing, ShareStep, SharedContent, Unshareable,
};
use tokio::io::unix::AsyncFd;
use tokio::runtime::Builder;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{sleep, sleep_until};
use x11rb::NONE;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::damage::ConnectionExt as _;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt as _, EventMask, PropertyNotifyEvent, Rectangle, Window,
};

use self::display::{Display, Named as _, NotOpened, XError};
use self::grab::{CursorSpot, Grab, Source};
use self::pacing::Next;
use super::picks::{AskedPick, Monitor, Offer, SharePicker, ShareTarget, SharedWindow, Thumbnails};
use super::{CaptureEnd, CaptureEvent, ShareOutput, SoundSource};
use crate::platform::media_engine::video_encoder::{EncodedSource, Encoding};
use crate::platform::pixels::{GpuPixels, Nv12Pixels};
use crate::ui::video::VideoFeed;

/// The sample rate a capture's sound would be reported at.
pub const SOUND_RATE: u32 = 48_000;
/// The channels a capture's sound would be reported in.
pub const SOUND_CHANNELS: u32 = 2;

/// How long a shared window's new size has to hold before it is captured
/// at it, so a drag isn't a new encoder at every step.
const RESIZE_SETTLE: Duration = Duration::from_millis(300);

/// How often the picker's thumbnails are taken again while it is open.
const THUMBNAIL_REFRESH: Duration = Duration::from_secs(1);

/// The name of the capture's thread.
const THREAD_NAME: &str = "screen-capture";

/// Whether this system's screen can be shared: checked once, the first
/// time it is asked.
pub fn screen_sharing() -> ScreenSharing {
    /// The answer, once checked.
    static CHECKED: OnceLock<ScreenSharing> = OnceLock::new();
    CHECKED.get_or_init(check).clone()
}

/// Whether the X server hands its picture to the GPU and a GPU here
/// encodes it.
fn check() -> ScreenSharing {
    let display = match Display::open() {
        Ok(display) => display,
        Err(NotOpened::NoX11Session) => return ScreenSharing::Unavailable(Unshareable::NoX11Session),
        Err(NotOpened::Missing(name)) => {
            return ScreenSharing::Unavailable(Unshareable::NoXExtension { name: name.to_owned() });
        }
        Err(NotOpened::NoGpu) => return ScreenSharing::Unavailable(Unshareable::NoGpuExport),
        Err(NotOpened::Refused(error)) => {
            return ScreenSharing::Unavailable(Unshareable::XServer {
                failure: error.to_string(),
            });
        }
    };
    if let Err(error) = exports(&display) {
        tracing::info!(?error, "the X server doesn't hand its picture to the GPU");
        return ScreenSharing::Unavailable(Unshareable::NoGpuExport);
    }
    match gpu_rgb_encoding(&display.render_node) {
        Ok(()) => ScreenSharing::Available,
        Err(error) => ScreenSharing::Unavailable(Unshareable::NoEncoder { device: error.device }),
    }
}

/// Whether the server hands a pixmap's buffer over.
fn exports(display: &Display) -> Result<(), XError> {
    let conn = &display.conn;
    let edge = 16;
    let pixmap = conn.generate_id().named("CreatePixmap")?;
    conn.create_pixmap(display::DEPTH, pixmap, display.root, edge, edge)
        .named("CreatePixmap")?;
    let size = Size::new(u32::from(edge), u32::from(edge)).ok_or(XError::Unexpected {
        request: "CreatePixmap",
        text: "an empty pixmap".to_owned(),
    })?;
    let exported = display.export(pixmap, size);
    conn.free_pixmap(pixmap).named("FreePixmap")?;
    exported.map(drop)
}

/// A frame of a screen; on Xorg the capture sends its own frames.
pub enum ScreenFrame {}

impl ScreenFrame {
    /// Hands the frame to `source` to send.
    pub const fn send_to(&self, _source: &NativeVideoSource) {
        match *self {}
    }

    /// The frame as GPUI draws it.
    #[must_use]
    pub const fn surface(&self) -> Option<SurfaceSource> {
        match *self {}
    }
}

/// What a capture is told.
enum Command {
    /// Ask the person again what to share.
    PickAgain,
    /// Capture at this quality from here on.
    Quality(ShareQuality),
    /// Capture nothing while paused; resumed, send a keyframe.
    Paused(bool),
}

/// A capture of a monitor the person picks. Dropping it stops it.
pub struct ScreenCapture {
    /// Tells the capture's thread what to do; dropped, it stops.
    commands: UnboundedSender<Command>,
}

impl ScreenCapture {
    /// Asks the person through `picker` which monitor to share, then
    /// captures it at `quality` into `output`, reporting to `on_event`.
    pub fn pick(
        quality: ShareQuality,
        output: ShareOutput,
        picker: SharePicker,
        on_event: impl for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync + 'static,
    ) -> Self {
        let (commands, commanded) = unbounded_channel();
        let on_event = Arc::new(on_event);
        let reporter = Arc::clone(&on_event);
        let started = thread::Builder::new().name(THREAD_NAME.to_owned()).spawn(move || {
            let runtime = Builder::new_current_thread().enable_all().build();
            let ended = match runtime {
                Ok(runtime) => runtime.block_on(capture(quality, output, &picker, commanded, &*reporter)),
                Err(error) => Err(CaptureEnd::Failed(os_failure(&error))),
            };
            if let Err(end) = ended {
                reporter(CaptureEvent::Ended(end));
            }
        });
        if let Err(error) = started {
            on_event(CaptureEvent::Ended(CaptureEnd::Failed(os_failure(&error))));
        }
        Self { commands }
    }

    /// Asks the person again what to share.
    pub fn pick_again(&self) {
        // A capture that is over takes no command.
        drop(self.commands.send(Command::PickAgain));
    }

    /// Captures at `quality` from here on.
    pub fn set_quality(&self, quality: ShareQuality) {
        drop(self.commands.send(Command::Quality(quality)));
    }

    /// Pauses or resumes the capture: while paused, nothing is captured or
    /// encoded; resumed, the next frame is a keyframe of what is shown now.
    pub fn set_paused(&self, paused: bool) {
        drop(self.commands.send(Command::Paused(paused)));
    }

    /// Stops the capture.
    pub fn stop(self) {
        drop(self);
    }
}

/// The capture couldn't start on the system: `error`, in the OS's terms.
fn os_failure(error: &io::Error) -> ShareError {
    ShareError::Failed {
        step: ShareStep::Start,
        domain: "OS".to_owned(),
        code: error.raw_os_error().map_or(0, i64::from),
        text: error.to_string(),
    }
}

/// A copy of the X server's socket, which Tokio waits on until the
/// server sends something.
#[expect(
    deprecated,
    reason = "the socket is an owned copy, open for as long as Tokio watches it, which is what the \
              unsafe constructor it points to asks of its caller"
)]
fn watch_socket(display: &Display) -> io::Result<AsyncFd<OwnedFd>> {
    AsyncFd::new(display.conn.stream().as_fd().try_clone_to_owned()?)
}

/// Where frames go to be sent, with a keyframe request seen while the
/// screen was unchanged kept for the next frame.
struct ShareSource {
    /// Where frames go.
    frames: NativeVideoSource,
    /// Whether a keyframe was asked for and not yet made.
    keyframe_owed: AtomicBool,
}

impl ShareSource {
    /// Whether a keyframe is asked for, keeping the request for the next
    /// frame.
    fn wants_keyframe(&self) -> bool {
        if self.frames.take_keyframe_request() {
            self.keyframe_owed.store(true, Ordering::Relaxed);
        }
        self.keyframe_owed.load(Ordering::Relaxed)
    }
}

impl EncodedSource for ShareSource {
    fn capture(&self, frame: &EncodedFrame, size: Size) {
        self.frames.capture(frame, size);
    }

    fn take_keyframe_request(&self) -> bool {
        self.keyframe_owed.swap(false, Ordering::Relaxed) | self.frames.take_keyframe_request()
    }

    fn take_bitrate(&self) -> Option<Bitrate> {
        self.frames.take_bitrate()
    }
}

/// The sharer's own picture of the share.
struct Preview {
    /// Makes it small on the GPU.
    previewer: Previewer,
    /// Its frames, as GPUI draws them.
    stream: VideoStream,
    /// Where it is shown.
    feed: VideoFeed,
    /// When it was last shown.
    shown: Option<Instant>,
}

impl Preview {
    /// A preview made on `display`'s GPU, shown in `feed`.
    fn open(display: &Display, feed: VideoFeed) -> Result<Self, CaptureEnd> {
        Ok(Self {
            previewer: Previewer::open_on(&display.render_node)
                .map_err(|error| CaptureEnd::Failed(encoder_failure(ShareStep::Start, &error)))?,
            stream: VideoStream::new(),
            feed,
            shown: None,
        })
    }

    /// The fewest seconds between two of its frames: 30 a second.
    const INTERVAL: Duration = Duration::from_micros(33_333);

    /// Shows `picture` at `size`, unless one was shown too recently. A
    /// picture that can't be made is logged: the share is sent anyway.
    fn show(&mut self, picture: &GpuRgbPicture, size: Size, now: Instant) {
        if self
            .shown
            .is_some_and(|shown| now.duration_since(shown) < Self::INTERVAL)
        {
            return;
        }
        self.shown = Some(now);
        let surface = self
            .previewer
            .preview(picture, size)
            .map_err(|error| error.to_string())
            .and_then(|small| self.surface(small));
        match surface {
            Ok(surface) => self.feed.show(surface),
            Err(error) => tracing::warn!(%error, "the share's own picture wasn't made"),
        }
    }

    /// `picture` as GPUI draws it: from its GPU buffer when the feed's
    /// window draws those, else read back.
    fn surface(&self, picture: GpuNv12Picture) -> Result<SurfaceSource, String> {
        if self.feed.is_drawn_from_gpu_buffers() {
            return self
                .stream
                .gpu_nv12_frame(
                    Arc::new(GpuPixels::new(picture, self.feed.gpu_buffers())),
                    YuvMatrix::Bt709,
                    YuvRange::Limited,
                    VideoRotation::None,
                )
                .map(SurfaceSource::from)
                .map_err(|error| format!("{error:?}"));
        }
        let in_memory = picture.download().map_err(|error| error.to_string())?;
        self.stream
            .nv12_frame(
                Arc::new(Nv12Pixels::from(in_memory)),
                YuvMatrix::Bt709,
                YuvRange::Limited,
                VideoRotation::None,
            )
            .map(SurfaceSource::from)
            .map_err(|error| format!("{error:?}"))
    }
}

/// Opens the share's encoder for pictures of a size.
type OpenEncoder = Box<dyn FnMut(Size) -> Result<Encoder, EncoderError> + Send>;

/// A monitor or a window captured into an encoder.
struct Shared {
    /// What is copied, and the pixmap it is copied into.
    grab: Grab,
    /// Encodes its pictures.
    encoding: Encoding<Encoder, OpenEncoder>,
    /// The size its pictures are encoded at.
    encoded: Size,
    /// The fewest seconds between two frames.
    interval: Duration,
    /// Whether the share moves to whichever window is focused.
    follows_focus: bool,
    /// Whether the cursor is drawn in its frames.
    cursor: ShareCursor,
    /// Its frames as last sent.
    sent: Sent,
    /// What it was last reported to show.
    shown: Option<ShareShowing>,
    /// Whose sound it was last reported to go with.
    sound_from: Option<SoundSource>,
}

impl Shared {
    /// What `grab` copies, encoded at `quality` on `display`'s GPU;
    /// moving to whichever window is focused when `follows_focus`.
    fn new(display: &Display, grab: Grab, quality: ShareQuality, follows_focus: bool) -> Result<Self, CaptureEnd> {
        let content = grab.picture().size();
        let config = sizing::encoder_config(content, quality).ok_or_else(|| {
            CaptureEnd::Failed(encoder_failure(
                ShareStep::Start,
                &format!("{} has no size the encoder takes", grab.name()),
            ))
        })?;
        let interval = Duration::from_secs(1)
            .checked_div(config.frame_rate().frames_a_second())
            .unwrap_or(Duration::from_secs(1));
        let gpu = display.render_node.clone();
        Ok(Self {
            grab,
            encoding: Encoding::new(Box::new(move |_| Encoder::open_on_gpu(config, &gpu))),
            encoded: config.size(),
            interval,
            follows_focus,
            cursor: quality.cursor,
            sent: Sent { at: None, cursor: None },
            shown: None,
            sound_from: None,
        })
    }
}

/// What changed since the last frame.
#[derive(Default)]
struct Changes {
    /// The screen changed where it is captured.
    damaged: bool,
    /// The pointer moved, or the cursor's image changed.
    pointer_moved: bool,
    /// What changed on the screen besides what is shared.
    screen: ScreenChanges,
    /// What happened to the shared window.
    window: WindowChange,
    /// When the shared window last changed size.
    resized_at: Option<Instant>,
}

/// What changed on the screen besides what is shared, since the last
/// frame.
#[derive(Default)]
struct ScreenChanges {
    /// The monitors changed.
    monitors: bool,
    /// Another window may have the focus.
    focus: bool,
}

/// What happened to the shared window since the last frame.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum WindowChange {
    /// Nothing that matters here.
    #[default]
    Same,
    /// It, or its frame, was shown or hidden.
    ShownOrHidden,
    /// It was closed.
    Closed,
}

impl WindowChange {
    /// Notes the window shown or hidden, unless it was closed.
    fn shown_or_hidden(&mut self) {
        if *self != Self::Closed {
            *self = Self::ShownOrHidden;
        }
    }
}

/// The frames as last sent.
struct Sent {
    /// When the last frame was sent; `None` before the first.
    at: Option<Instant>,
    /// Where the cursor was drawn in it.
    cursor: CursorSpot,
}

/// Captures what the person picks until the capture is dropped; `Ok` when
/// it was, else why it is over.
async fn capture(
    mut quality: ShareQuality,
    output: ShareOutput,
    picker: &SharePicker,
    mut commands: UnboundedReceiver<Command>,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<(), CaptureEnd> {
    let display = Display::open().map_err(unopened)?;
    let Some(target) = ask(&display, picker, &mut commands).await? else {
        return Ok(());
    };
    let starting = |error: XError| CaptureEnd::Failed(error.at(ShareStep::Start));
    watch_screen(&display).map_err(starting)?;
    watch_pointer(&display, quality.cursor).map_err(starting)?;
    let socket = watch_socket(&display).map_err(|error| CaptureEnd::Failed(os_failure(&error)))?;
    let Some((target, follows_focus)) = first_source(&display, &socket, target, &mut commands, &mut quality).await?
    else {
        return Ok(());
    };
    let source = ShareSource {
        frames: output.frames,
        keyframe_owed: AtomicBool::new(false),
    };
    let mut preview = Preview::open(&display, output.feed)?;
    let mut shared = Shared::new(
        &display,
        Grab::new(&display, target).map_err(starting)?,
        quality,
        follows_focus,
    )?;
    report(on_event, &mut shared);
    let mut changes = Changes::default();
    let mut asking: Option<(Offer, AskedPick)> = None;
    let mut paused = false;
    loop {
        let settled;
        (shared, settled) = follow(&display, shared, &mut changes, quality, on_event)?;
        let moved = changes.damaged || changes.pointer_moved;
        let wake = match pacing::next(
            Instant::now(),
            shared.sent.at,
            shared.interval,
            moved,
            source.wants_keyframe(),
        ) {
            // Changes and keyframe requests wait for the resume.
            _ if paused => settled,
            Next::Send { idle } => {
                send_frame(
                    &display,
                    &mut shared,
                    &source,
                    &mut preview,
                    &mut changes,
                    idle,
                    on_event,
                )?;
                // The frame's requests may have read events in.
                continue;
            }
            Next::Wait(until) => Some(settled.map_or(until, |settled| until.min(settled))),
        };
        let is_asking = asking.is_some();
        let answer = async {
            match &mut asking {
                Some((_, asked)) => (&mut asked.answer).await.ok(),
                None => pending().await,
            }
        };
        select! {
            ready = socket.readable() => {
                let mut guard = ready.map_err(|_unwatched| CaptureEnd::Failed(ShareError::CaptureLost))?;
                guard.clear_ready();
            }
            command = commands.recv() => match command {
                None => return Ok(()),
                Some(Command::Quality(chosen)) => {
                    let was = mem::replace(&mut quality, chosen);
                    shared = rechoose(&display, shared, was, chosen, &mut changes, on_event)?;
                }
                Some(Command::Paused(now)) => pause(&mut paused, now, &mut changes, &source),
                Some(Command::PickAgain) => {
                    let offer = offer(&display)?;
                    if let Some(asked) = picker.ask(offer.clone(), thumbnails_of(&display, &offer)) {
                        asking = Some((offer, asked));
                    }
                }
            },
            answered = answer => {
                asking = None;
                // Nothing picked keeps what is shared.
                if let Some(target) = answered {
                    changes.resized_at = None;
                    shared = repick(&display, shared, target, quality, on_event)?;
                }
            }
            () = sleep(THUMBNAIL_REFRESH), if is_asking => {
                if let Some((offer, asked)) = &asking {
                    refresh_thumbnails(&display, offer, asked);
                }
            }
            () = until(wake) => {}
        }
    }
}

/// Pauses the capture, or resumes it when `paused` and `now` isn't: what
/// is shown then goes out at once, decodable alone.
fn pause(paused: &mut bool, now: bool, changes: &mut Changes, source: &ShareSource) {
    if mem::replace(paused, now) && !now {
        changes.damaged = true;
        source.keyframe_owed.store(true, Ordering::Relaxed);
    }
}

/// Resolves at `wake`; never when there is none.
async fn until(wake: Option<Instant>) {
    match wake {
        Some(wake) => sleep_until(wake.into()).await,
        None => pending().await,
    }
}

/// Reads the server's events and follows what is shared: a window closed
/// ends the share, or is held when the share follows the focus, one shown
/// or hidden is looked at again, a monitor moved or resized and a window's
/// settled new size are captured anew, and the share moves to the window
/// focused when it follows the focus. Gives what is shared, and when a
/// window's new size settles, if it is changing.
fn follow(
    display: &Display,
    mut shared: Shared,
    changes: &mut Changes,
    quality: ShareQuality,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<(Shared, Option<Instant>), CaptureEnd> {
    if let Err(error) = drain_events(display, &mut shared, changes) {
        hold(display, &mut shared, error, on_event)?;
    }
    match mem::take(&mut changes.window) {
        WindowChange::Closed if shared.follows_focus => {
            shared.grab.let_window_go();
            show(on_event, &mut shared);
        }
        // Closing the shared window is the person ending the share.
        WindowChange::Closed => return Err(CaptureEnd::ByPerson),
        WindowChange::ShownOrHidden => {
            match shared.grab.check_viewable(display) {
                Ok(()) => show(on_event, &mut shared),
                Err(error) => hold(display, &mut shared, error, on_event)?,
            }
            changes.damaged = true;
        }
        WindowChange::Same => {}
    }
    if mem::take(&mut changes.screen.focus)
        && shared.follows_focus
        && let Some(window) = windows::active(display).map_err(capturing)?
        && Some(window.id) != shared.grab.window().map(|(shared_window, _)| shared_window)
    {
        changes.resized_at = None;
        shared = move_to(display, shared, window, quality, on_event)?;
    }
    if mem::take(&mut changes.screen.monitors)
        && let Some(monitor) = shared.grab.monitor()
    {
        match monitor_now(display, monitor).map_err(capturing)? {
            MonitorNow::Same => {}
            MonitorNow::Changed(monitor) => {
                let follows_focus = shared.follows_focus;
                shared = replace(
                    display,
                    shared,
                    Source::Monitor(monitor),
                    quality,
                    follows_focus,
                    on_event,
                )?;
            }
            MonitorNow::Unplugged => return Err(unplugged(monitor)),
        }
    }
    let settled = changes.resized_at.map(|at| at.checked_add(RESIZE_SETTLE).unwrap_or(at));
    if settled.is_some_and(|settled| settled <= Instant::now()) {
        changes.resized_at = None;
        let (target, follows_focus) = (shared.grab.source(), shared.follows_focus);
        shared = replace(display, shared, target, quality, follows_focus, on_event)?;
        return Ok((shared, None));
    }
    Ok((shared, settled))
}

/// The capture's end when the server refused a request it made.
fn capturing(error: XError) -> CaptureEnd {
    CaptureEnd::Failed(error.at(ShareStep::Capture))
}

/// Holds the share when `error` came from the window it follows being
/// gone: its last picture is sent until another window is focused.
///
/// # Errors
///
/// The share is over: by the person when the window it doesn't follow
/// was closed, else failed.
fn hold(
    display: &Display,
    shared: &mut Shared,
    error: XError,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<(), CaptureEnd> {
    let window = shared.grab.window().map(|(window, _)| window);
    match capture_failed(display, window, error) {
        CaptureEnd::ByPerson if shared.follows_focus => {
            shared.grab.let_window_go();
            show(on_event, shared);
            Ok(())
        }
        end @ (CaptureEnd::ByPerson | CaptureEnd::Failed(_)) => Err(end),
    }
}

/// The capture's end when the X server couldn't be opened: `opening`.
fn unopened(opening: NotOpened) -> CaptureEnd {
    CaptureEnd::Failed(match opening {
        NotOpened::Refused(error) => error.at(ShareStep::Pick),
        NotOpened::NoX11Session | NotOpened::Missing(_) | NotOpened::NoGpu => ShareError::Unavailable,
    })
}

/// Sends a frame of what `shared` captures: copied again when it or the
/// cursor changed while it is on screen, else the last copy again for a
/// keyframe asked for or, once `idle` long, to show the share is still
/// there.
fn send_frame(
    display: &Display,
    shared: &mut Shared,
    source: &ShareSource,
    preview: &mut Preview,
    changes: &mut Changes,
    idle: bool,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<(), CaptureEnd> {
    let now = Instant::now();
    let cursor = match quality::drawn_at(shared.cursor, || shared.grab.cursor_spot(display)) {
        Ok(cursor) => cursor,
        Err(error) => {
            hold(display, shared, error, on_event)?;
            None
        }
    };
    // A window off screen has no picture: its last one is sent again.
    let copy = shared.grab.viewable() && (changes.damaged || cursor != shared.sent.cursor || shared.sent.at.is_none());
    changes.damaged = false;
    changes.pointer_moved = false;
    if !(copy || idle || source.wants_keyframe()) {
        return Ok(());
    }
    if copy && let Err(error) = take(display, &mut shared.grab, cursor) {
        hold(display, shared, error, on_event)?;
    }
    let picture = CapturedPicture::GpuRgb(shared.grab.picture().clone());
    shared
        .encoding
        .encode(&picture, source)
        .map_err(|error| CaptureEnd::Failed(encoder_failure(ShareStep::Capture, &error)))?;
    if copy && let Some(size) = sizing::preview_size(shared.encoded) {
        preview.show(shared.grab.picture(), size, now);
    }
    shared.sent = Sent { at: Some(now), cursor };
    Ok(())
}

/// Copies what `grab` shares, with the cursor drawn in at `cursor`, and
/// has its damage reported again from here on.
fn take(display: &Display, grab: &mut Grab, cursor: CursorSpot) -> Result<(), XError> {
    display
        .conn
        .damage_subtract(grab.damage(), NONE, NONE)
        .named("DamageSubtract")?;
    grab.take(display, cursor)
}

/// The capture's end when the server refused a request while capturing,
/// with `window` shared: closing the window is the person ending the
/// share, whatever request found it gone.
fn capture_failed(display: &Display, window: Option<Window>, error: XError) -> CaptureEnd {
    let refused = matches!(
        error,
        XError::Refused {
            request: _,
            code: _,
            text: _
        }
    );
    if refused && window.is_some_and(|window| !windows::exists(display, window)) {
        return CaptureEnd::ByPerson;
    }
    CaptureEnd::Failed(error.at(ShareStep::Capture))
}

/// The share is over: `monitor` was unplugged.
fn unplugged(monitor: &Monitor) -> CaptureEnd {
    CaptureEnd::Failed(ShareError::Failed {
        step: ShareStep::Capture,
        domain: "RandR".to_owned(),
        code: 0,
        text: format!("{} was unplugged", monitor.output),
    })
}

/// The encoder failed at `step`: `error`, in VA-API's terms.
fn encoder_failure(step: ShareStep, error: &impl ToString) -> ShareError {
    ShareError::Failed {
        step,
        domain: "VA-API".to_owned(),
        code: 0,
        text: error.to_string(),
    }
}

/// `shared` replaced by `target` captured at `quality`, moving to
/// whichever window is focused when `follows_focus`, reported.
fn replace(
    display: &Display,
    shared: Shared,
    target: Source,
    quality: ShareQuality,
    follows_focus: bool,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<Shared, CaptureEnd> {
    let window = match &target {
        Source::Monitor(_) => None,
        Source::Window(window) => Some(window.id),
    };
    let failed = |error: XError| capture_failed(display, window, error);
    shared.grab.free(display).map_err(failed)?;
    let mut replaced = Shared::new(
        display,
        Grab::new(display, target).map_err(failed)?,
        quality,
        follows_focus,
    )?;
    replaced.sound_from = shared.sound_from;
    report(on_event, &mut replaced);
    Ok(replaced)
}

/// `shared` sent at `chosen` from here on, where it was sent at `was`: the
/// encoder opened again for another size or frame rate, the cursor drawn
/// or left out from the next frame on.
fn rechoose(
    display: &Display,
    mut shared: Shared,
    was: ShareQuality,
    chosen: ShareQuality,
    changes: &mut Changes,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<Shared, CaptureEnd> {
    let differs = quality::requalified(was, chosen);
    if differs.reopens_encoder() {
        shared = requality(display, shared, chosen, on_event)?;
    }
    if let Some(cursor) = differs.cursor() {
        shared.cursor = cursor;
        // Its image may have changed while it was left out.
        shared.grab.cursor_changed();
        watch_pointer(display, cursor).map_err(capturing)?;
        // The frame with it drawn or left out is due now.
        changes.pointer_moved = true;
    }
    Ok(shared)
}

/// `shared` encoded at `quality` from here on, reported. What is shared
/// stays as it is, a window held after it was closed too.
fn requality(
    display: &Display,
    shared: Shared,
    quality: ShareQuality,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<Shared, CaptureEnd> {
    let Shared {
        grab,
        encoding,
        encoded: _,
        interval: _,
        follows_focus,
        cursor: _,
        sent: _,
        shown: _,
        sound_from,
    } = shared;
    drop(encoding);
    let mut requalified = Shared::new(display, grab, quality, follows_focus)?;
    requalified.sound_from = sound_from;
    report(on_event, &mut requalified);
    Ok(requalified)
}

/// `shared` replaced by what the person picked again: the focused window
/// moves the share to the window focused now, or keeps it as it is until
/// another is.
fn repick(
    display: &Display,
    mut shared: Shared,
    target: ShareTarget,
    quality: ShareQuality,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<Shared, CaptureEnd> {
    match target {
        ShareTarget::Monitor(monitor) => replace(display, shared, Source::Monitor(monitor), quality, false, on_event),
        ShareTarget::Window(window) => replace(display, shared, Source::Window(window), quality, false, on_event),
        ShareTarget::FocusedWindow => {
            shared.follows_focus = true;
            let shared_window = shared.grab.window().map(|(window, _)| window);
            match windows::active(display).map_err(capturing)? {
                Some(window) if Some(window.id) != shared_window => move_to(display, shared, window, quality, on_event),
                Some(_) | None => {
                    show(on_event, &mut shared);
                    Ok(shared)
                }
            }
        }
    }
}

/// `shared` moved to `window`, which has the focus now, reported; kept as
/// it is when `window` can't be captured, such as one already gone.
fn move_to(
    display: &Display,
    shared: Shared,
    window: SharedWindow,
    quality: ShareQuality,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<Shared, CaptureEnd> {
    let grab = match Grab::new(display, Source::Window(window)) {
        Ok(grab) => grab,
        Err(XError::Lost) => return Err(capturing(XError::Lost)),
        Err(
            error @ (XError::Refused {
                request: _,
                code: _,
                text: _,
            }
            | XError::Unexpected { request: _, text: _ }),
        ) => {
            tracing::warn!(
                ?error,
                "the focused window couldn't be captured; the share stays as it is"
            );
            return Ok(shared);
        }
    };
    let Shared {
        grab: old,
        encoding,
        encoded: _,
        interval: _,
        follows_focus: _,
        cursor: _,
        sent: _,
        shown: _,
        sound_from,
    } = shared;
    drop(encoding);
    old.free(display).map_err(capturing)?;
    let mut moved = Shared::new(display, grab, quality, true)?;
    moved.sound_from = sound_from;
    report(on_event, &mut moved);
    Ok(moved)
}

/// What the share starts at for `target`, and whether it follows the
/// focus: for the focused window, the first window other than Loaf's to
/// have the focus, waited for. `None` when the capture was dropped
/// meanwhile.
async fn first_source(
    display: &Display,
    socket: &AsyncFd<OwnedFd>,
    target: ShareTarget,
    commands: &mut UnboundedReceiver<Command>,
    quality: &mut ShareQuality,
) -> Result<Option<(Source, bool)>, CaptureEnd> {
    match target {
        ShareTarget::Monitor(monitor) => Ok(Some((Source::Monitor(monitor), false))),
        ShareTarget::Window(window) => Ok(Some((Source::Window(window), false))),
        ShareTarget::FocusedWindow => Ok(wait_for_focus(display, socket, commands, quality)
            .await?
            .map(|window| (Source::Window(window), true))),
    }
}

/// Waits until a window other than Loaf's has the focus; `None` when the
/// capture was dropped meanwhile. A quality chosen meanwhile is kept for
/// the share.
async fn wait_for_focus(
    display: &Display,
    socket: &AsyncFd<OwnedFd>,
    commands: &mut UnboundedReceiver<Command>,
    quality: &mut ShareQuality,
) -> Result<Option<SharedWindow>, CaptureEnd> {
    let starting = |error: XError| CaptureEnd::Failed(error.at(ShareStep::Start));
    loop {
        if let Some(window) = windows::active(display).map_err(starting)? {
            return Ok(Some(window));
        }
        // Events read in while asking are looked at before waiting for more.
        while !focus_moved(display).map_err(starting)? {
            select! {
                ready = socket.readable() => {
                    let mut guard = ready.map_err(|_unwatched| CaptureEnd::Failed(ShareError::CaptureLost))?;
                    guard.clear_ready();
                }
                command = commands.recv() => match command {
                    None => return Ok(None),
                    Some(Command::Quality(chosen)) => *quality = chosen,
                    // Nothing is shared yet to pick again from, or to pause.
                    Some(Command::PickAgain | Command::Paused(_)) => {}
                },
            }
        }
    }
}

/// Reads every event the server sent while nothing is shared yet: whether
/// another window may have the focus.
fn focus_moved(display: &Display) -> Result<bool, XError> {
    let mut moved = false;
    while let Some(event) = display.conn.poll_for_event().named("PollForEvent")? {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "nothing but the focus matters before anything is shared"
        )]
        match event {
            Event::PropertyNotify(notify) if is_focus_change(display, &notify) => moved = true,
            Event::Error(error) => return Err(XError::refused("a request", &error)),
            _ => {}
        }
    }
    Ok(moved)
}

/// Whether `notify` says another window may have the focus.
fn is_focus_change(display: &Display, notify: &PropertyNotifyEvent) -> bool {
    notify.window == display.root && notify.atom == display.atoms._NET_ACTIVE_WINDOW
}

/// The monitors and windows that can be shared.
///
/// # Errors
///
/// A failure when they couldn't be listed.
fn offer(display: &Display) -> Result<Offer, CaptureEnd> {
    let listing = |error: XError| CaptureEnd::Failed(error.at(ShareStep::Pick));
    Ok(Offer {
        monitors: display.monitors().map_err(listing)?,
        windows: windows::list(display).map_err(listing)?,
    })
}

/// Asks the person through `picker` what to share, keeping the thumbnails
/// current until they answer; `None` when the capture was dropped
/// meanwhile.
///
/// # Errors
///
/// [`CaptureEnd::ByPerson`] when nothing was picked; a failure when what
/// can be shared couldn't be listed.
async fn ask(
    display: &Display,
    picker: &SharePicker,
    commands: &mut UnboundedReceiver<Command>,
) -> Result<Option<ShareTarget>, CaptureEnd> {
    let offer = offer(display)?;
    let Some(mut asked) = picker.ask(offer.clone(), thumbnails_of(display, &offer)) else {
        return Err(CaptureEnd::ByPerson);
    };
    loop {
        select! {
            answer = &mut asked.answer => return answer.map(Some).map_err(|_unanswered| CaptureEnd::ByPerson),
            command = commands.recv() => {
                if command.is_none() {
                    return Ok(None);
                }
            }
            () = sleep(THUMBNAIL_REFRESH) => refresh_thumbnails(display, &offer, &asked),
        }
    }
}

/// The thumbnails of what `offer` holds. Ones that can't be taken are
/// logged: the picker shows what can be shared without them.
fn thumbnails_of(display: &Display, offer: &Offer) -> Thumbnails {
    thumbnails::take(display, offer).unwrap_or_else(|error| {
        tracing::warn!(?error, "the picker's thumbnails weren't taken");
        Thumbnails::none_for(offer)
    })
}

/// Takes the thumbnails again for an open request.
fn refresh_thumbnails(display: &Display, offer: &Offer, asked: &AskedPick) {
    // A request that was answered meanwhile takes none.
    drop(asked.thumbnails.send(thumbnails_of(display, offer)));
}

/// Reports the size `shared` is encoded at, and what it shows.
fn report(on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync), shared: &mut Shared) {
    on_event(CaptureEvent::Sized {
        width: shared.encoded.width(),
        height: shared.encoded.height(),
    });
    show(on_event, shared);
}

/// Reports what `shared` shows, and whose sound goes with it, when it
/// isn't what was last reported.
fn show(on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync), shared: &mut Shared) {
    let showing = showing(shared);
    if shared.shown.as_ref() != Some(&showing) {
        on_event(CaptureEvent::Showing(showing.clone()));
        shared.shown = Some(showing);
    }
    let sound = shared.grab.sound_source();
    if shared.sound_from != Some(sound) {
        on_event(CaptureEvent::SoundFrom(sound));
        shared.sound_from = Some(sound);
    }
}

/// What `shared` shows.
fn showing(shared: &Shared) -> ShareShowing {
    let grab = &shared.grab;
    let (title, on_screen) = (grab.name().to_owned(), grab.viewable());
    let content = match (grab.window(), shared.follows_focus) {
        (None, _) => SharedContent::Screen,
        (Some(_), false) => SharedContent::Window { title, on_screen },
        (Some(_), true) => SharedContent::FocusedWindow { title, on_screen },
    };
    ShareShowing {
        content,
        source_fits: sizing::source_fits(grab.picture().size()),
    }
}

/// Asks the server to report what the capture waits on besides what is
/// shared and the pointer: the monitors and the focus.
fn watch_screen(display: &Display) -> Result<(), XError> {
    let conn = &display.conn;
    conn.change_window_attributes(
        display.root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .named("ChangeWindowAttributes")?;
    conn.randr_select_input(display.root, randr::NotifyMask::SCREEN_CHANGE)
        .named("RRSelectInput")?;
    conn.flush().named("Flush")?;
    Ok(())
}

/// Asks the server to report the pointer's moves and the cursor's image
/// while the cursor is drawn, and to stop while it is left out.
fn watch_pointer(display: &Display, cursor: ShareCursor) -> Result<(), XError> {
    let conn = &display.conn;
    let (shape, motion) = match cursor {
        ShareCursor::Shown => (
            xfixes::CursorNotifyMask::DISPLAY_CURSOR,
            vec![xinput::XIEventMask::RAW_MOTION],
        ),
        // An empty mask takes the selection back.
        ShareCursor::Hidden => (xfixes::CursorNotifyMask::from(0_u8), vec![]),
    };
    conn.xfixes_select_cursor_input(display.root, shape)
        .named("XFixesSelectCursorInput")?;
    conn.xinput_xi_select_events(
        display.root,
        &[xinput::EventMask {
            deviceid: xinput::Device::ALL_MASTER.into(),
            mask: motion,
        }],
    )
    .named("XISelectEvents")?;
    conn.flush().named("Flush")?;
    Ok(())
}

/// Reads every event the server sent, noting what they change.
fn drain_events(display: &Display, shared: &mut Shared, changes: &mut Changes) -> Result<(), XError> {
    let area = shared.grab.area();
    let damage = shared.grab.damage();
    let (window, frame) = shared.grab.window().unzip();
    let watched = |id| Some(id) == window || Some(id) == frame;
    let mut rearm = false;
    while let Some(event) = display.conn.poll_for_event().named("PollForEvent")? {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "the server sends only what was asked for, and more of it is ignored"
        )]
        match event {
            Event::DamageNotify(notify) if notify.damage == damage => {
                rearm = true;
                changes.damaged |= overlaps(notify.area, area);
            }
            Event::DestroyNotify(notify) if Some(notify.window) == window => changes.window = WindowChange::Closed,
            Event::MapNotify(notify) if watched(notify.window) => changes.window.shown_or_hidden(),
            Event::UnmapNotify(notify) if watched(notify.window) => changes.window.shown_or_hidden(),
            Event::ConfigureNotify(notify)
                if Some(notify.window) == window && (notify.width, notify.height) != shared.grab.size() =>
            {
                changes.resized_at = Some(Instant::now());
            }
            Event::XinputRawMotion(_) => changes.pointer_moved = true,
            Event::XfixesCursorNotify(_) => {
                shared.grab.cursor_changed();
                changes.pointer_moved = true;
            }
            Event::RandrScreenChangeNotify(_) => changes.screen.monitors = true,
            Event::PropertyNotify(notify) if is_focus_change(display, &notify) => changes.screen.focus = true,
            Event::Error(error) => return Err(XError::refused("a request", &error)),
            _ => {}
        }
    }
    // Damage elsewhere on the screen is let go, so the next change here
    // is reported.
    if rearm && !changes.damaged {
        display
            .conn
            .damage_subtract(damage, NONE, NONE)
            .named("DamageSubtract")?;
        display.conn.flush().named("Flush")?;
    }
    Ok(())
}

/// Whether two rectangles on the screen overlap.
fn overlaps(one: Rectangle, other: Rectangle) -> bool {
    let end = |start: i16, length: u16| i32::from(start).saturating_add(i32::from(length));
    i32::from(one.x) < end(other.x, other.width)
        && i32::from(other.x) < end(one.x, one.width)
        && i32::from(one.y) < end(other.y, other.height)
        && i32::from(other.y) < end(one.y, one.height)
}

/// A captured monitor, as it is now.
enum MonitorNow {
    /// As it was.
    Same,
    /// Moved, or changed size.
    Changed(Monitor),
    /// Gone.
    Unplugged,
}

/// `monitor` as it is now.
///
/// # Errors
///
/// The server refused to list monitors.
fn monitor_now(display: &Display, monitor: &Monitor) -> Result<MonitorNow, XError> {
    let now = display
        .monitors()?
        .into_iter()
        .find(|listed| listed.output == monitor.output);
    Ok(match now {
        None => MonitorNow::Unplugged,
        Some(now) if now == *monitor => MonitorNow::Same,
        Some(now) => MonitorNow::Changed(now),
    })
}

#[cfg(test)]
mod unit_tests {
    use std::process;
    use std::sync::mpsc::{Receiver, channel};

    use gpui::VideoPixels;
    use livekit::webrtc::video_source::VideoResolution;
    use loaf_core::calls::{ShareCursor, ShareFrameRate, ShareResolution};

    use super::*;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ChangeWindowAttributesAux, ColormapAlloc, ConfigureWindowAux, CreateWindowAux, PropMode,
        Screen, VisualClass, Visualid, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    use crate::platform::screen_capture::picks::{SharedWindow, share_picks};

    /// How long a capture gets to do what a test waits for.
    const WAIT: Duration = Duration::from_secs(10);

    /// Longer than a share holds still before it sends its picture again.
    const IDLE_HELD: Duration = Duration::from_millis(1500);

    /// A quality of `resolution` at 30 frames a second.
    fn at(resolution: ShareResolution) -> ShareQuality {
        ShareQuality {
            resolution,
            frame_rate: ShareFrameRate::Fps30,
            ..ShareQuality::default()
        }
    }

    /// What a capture reported: a size, or its end.
    #[derive(Debug, PartialEq, Eq)]
    enum Reported {
        Sized(u32, u32),
        Ended(CaptureEnd),
    }

    /// A capture at `quality` whose picks `answer` makes, with what it
    /// reports and its own picture's feed.
    struct Rig {
        capture: ScreenCapture,
        reported: Receiver<Reported>,
        showing: Receiver<ShareShowing>,
        feed: VideoFeed,
    }

    impl Rig {
        fn start(quality: ShareQuality, answer: impl Fn(PickRequest) + Send + 'static) -> Self {
            let (picker, requests) = share_picks();
            tokio::spawn(async move {
                while let Some(request) = requests.next().await {
                    answer(request);
                }
            });
            let (report, reported) = channel();
            let (show, showing) = channel();
            let feed = VideoFeed::new();
            let output = ShareOutput {
                frames: NativeVideoSource::new_encoded(VideoResolution {
                    width: 1920,
                    height: 1080,
                }),
                feed: feed.clone(),
            };
            let capture = ScreenCapture::pick(quality, output, picker, move |event| {
                let reported = match event {
                    CaptureEvent::Sized { width, height } => Reported::Sized(width, height),
                    CaptureEvent::Ended(end) => Reported::Ended(end),
                    CaptureEvent::Showing(shown) => return drop(show.send(shown)),
                    CaptureEvent::Frame(_) | CaptureEvent::Sound(_) | CaptureEvent::SoundFrom(_) => return,
                };
                drop(report.send(reported));
            });
            Self {
                capture,
                reported,
                showing,
                feed,
            }
        }

        /// What the capture next says it shows.
        fn next_showing(&self) -> ShareShowing {
            self.showing.recv_timeout(WAIT).unwrap()
        }

        fn next(&self) -> Reported {
            self.reported.recv_timeout(WAIT).unwrap()
        }
    }

    use super::super::picks::PickRequest;

    /// The first monitor, as the capture lists it.
    fn first_monitor() -> Monitor {
        Display::open().unwrap().monitors().unwrap().remove(0)
    }

    /// The size `monitor` is encoded at for `quality`.
    fn encoded(monitor: &Monitor, quality: ShareQuality) -> Reported {
        let size = Size::new(u32::from(monitor.width), u32::from(monitor.height)).unwrap();
        let encoded = sizing::encoder_config(size, quality).unwrap().size();
        Reported::Sized(encoded.width(), encoded.height())
    }

    /// Picks the first monitor offered.
    fn pick_first(request: PickRequest) {
        let first = request.offer().monitors.first().unwrap().clone();
        request.pick(ShareTarget::Monitor(first));
    }

    /// An answer that picks `window`, whether offered or not.
    fn pick_window(window: Window) -> impl Fn(PickRequest) + Send + 'static {
        move |request| {
            request.pick(ShareTarget::Window(SharedWindow {
                id: window,
                title: "a test window".to_owned(),
                icon: None,
                away: None,
            }));
        }
    }

    /// A connection of the test's own, to make windows with.
    struct Windows {
        conn: RustConnection,
        root: Screen,
    }

    impl Windows {
        fn new() -> Self {
            let (conn, screen) = x11rb::connect(None).unwrap();
            let root = conn.setup().roots[screen].clone();
            Self { conn, root }
        }

        /// A window `width` by `height` in `parent`, filled with `pixel`,
        /// that no window manager takes, so it shows on no workspace.
        fn make(&self, parent: Window, (width, height): (u16, u16), pixel: u32) -> Window {
            self.make_on(
                parent,
                (width, height),
                pixel,
                (self.root.root_depth, self.root.root_visual, NONE),
            )
        }

        /// Like [`Self::make`], with its own depth, visual and colormap.
        fn make_on(
            &self,
            parent: Window,
            (width, height): (u16, u16),
            pixel: u32,
            kind: (u8, Visualid, u32),
        ) -> Window {
            let (depth, visual, colormap) = kind;
            let window = self.conn.generate_id().unwrap();
            let mut aux = CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(pixel)
                .border_pixel(0);
            if colormap != NONE {
                aux = aux.colormap(colormap);
            }
            self.conn
                .create_window(
                    depth,
                    window,
                    parent,
                    0,
                    0,
                    width,
                    height,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    visual,
                    &aux,
                )
                .unwrap();
            self.conn.map_window(window).unwrap();
            self.conn.flush().unwrap();
            window
        }

        /// Fills `window` with `pixel` again.
        fn fill(&self, window: Window, pixel: u32) {
            self.conn
                .change_window_attributes(window, &ChangeWindowAttributesAux::new().background_pixel(pixel))
                .unwrap();
            self.conn.clear_area(false, window, 0, 0, 0, 0).unwrap();
            self.conn.flush().unwrap();
        }
    }

    /// The size a window `width` by `height` is encoded at for `quality`.
    fn encoded_window(width: u32, height: u32, quality: ShareQuality) -> Reported {
        let encoded = sizing::encoder_config(Size::new(width, height).unwrap(), quality)
            .unwrap()
            .size();
        Reported::Sized(encoded.width(), encoded.height())
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn the_screen_can_be_shared_on_this_xorg_session() {
        assert_eq!(check(), ScreenSharing::Available);
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_picked_monitor_is_captured_at_the_chosen_size_and_shown_to_the_sharer() {
        let quality = at(ShareResolution::P720);
        let rig = Rig::start(quality, pick_first);

        assert_eq!(rig.next(), encoded(&first_monitor(), quality));
        let started = Instant::now();
        while !rig.feed.has_frame() {
            assert!(started.elapsed() < WAIT, "the sharer's picture never came");
            sleep(Duration::from_millis(20)).await;
        }
        assert!(rig.reported.try_recv().is_err(), "the capture reported more");
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_picked_monitor_is_reported_as_a_screen() {
        let rig = Rig::start(at(ShareResolution::P720), pick_first);
        let monitor = first_monitor();

        assert_eq!(
            rig.next_showing(),
            ShareShowing {
                content: SharedContent::Screen,
                source_fits: monitor.width.max(monitor.height) <= 4096,
            }
        );
    }

    /// The mean luma of the top-left `side` by `side` pixels of the
    /// sharer's picture; `None` until it has one in memory.
    fn corner_luma(feed: &VideoFeed, side: usize) -> Option<u64> {
        let Some(SurfaceSource::Frame(frame)) = feed.latest() else {
            return None;
        };
        let VideoPixels::Nv12(planes) = frame.pixels() else {
            return None;
        };
        let (luma, stride) = planes.plane(0);
        let stride = usize::try_from(stride).unwrap();
        let sum: u64 = luma
            .chunks(stride)
            .take(side)
            .flat_map(|row| &row[..side])
            .map(|&value| u64::from(value))
            .sum();
        sum.checked_div(u64::try_from(side.checked_mul(side)?).ok()?)
    }

    /// Waits until the sharer's picture's corner holds `holds`.
    async fn wait_for_corner(feed: &VideoFeed, holds: impl Fn(u64) -> bool) {
        let started = Instant::now();
        while !corner_luma(feed, 32).is_some_and(&holds) {
            assert!(started.elapsed() < WAIT, "the corner reads {:?}", corner_luma(feed, 32));
            sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    fn the_x_server_names_the_render_node_of_its_gpu() {
        let display = Display::open().unwrap();

        let name = display.render_node.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(name.starts_with("renderD"), "{}", display.render_node.display());
        assert!(display.render_node.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_change_on_the_monitor_reaches_the_sharers_picture() {
        let monitor = first_monitor();
        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].clone();
        let window = conn.generate_id().unwrap();
        conn.create_window(
            0,
            window,
            root.root,
            monitor.x,
            monitor.y,
            512,
            512,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(root.white_pixel),
        )
        .unwrap();
        conn.map_window(window).unwrap();
        conn.flush().unwrap();
        let rig = Rig::start(at(ShareResolution::P720), pick_first);

        wait_for_corner(&rig.feed, |luma| luma > 200).await;
        conn.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().background_pixel(root.black_pixel),
        )
        .unwrap();
        conn.clear_area(false, window, 0, 0, 0, 0).unwrap();
        conn.flush().unwrap();

        wait_for_corner(&rig.feed, |luma| luma < 50).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_paused_share_sends_no_change_until_it_is_resumed() {
        let monitor = first_monitor();
        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].clone();
        let window = conn.generate_id().unwrap();
        conn.create_window(
            0,
            window,
            root.root,
            monitor.x,
            monitor.y,
            512,
            512,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(root.white_pixel),
        )
        .unwrap();
        conn.map_window(window).unwrap();
        conn.flush().unwrap();
        let rig = Rig::start(at(ShareResolution::P720), pick_first);
        wait_for_corner(&rig.feed, |luma| luma > 200).await;

        rig.capture.set_paused(true);
        // The capture takes commands between frames: one due goes out first.
        sleep(Duration::from_millis(200)).await;
        conn.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().background_pixel(root.black_pixel),
        )
        .unwrap();
        conn.clear_area(false, window, 0, 0, 0, 0).unwrap();
        conn.flush().unwrap();
        sleep(IDLE_HELD).await;
        assert!(
            corner_luma(&rig.feed, 32).is_some_and(|luma| luma > 200),
            "a paused share sent a frame"
        );

        rig.capture.set_paused(false);
        wait_for_corner(&rig.feed, |luma| luma < 50).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn another_quality_is_captured_at_its_size() {
        let rig = Rig::start(at(ShareResolution::P720), pick_first);
        rig.next();

        rig.capture.set_quality(at(ShareResolution::P1080));

        assert_eq!(rig.next(), encoded(&first_monitor(), at(ShareResolution::P1080)));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn hiding_and_showing_the_cursor_keeps_the_share_and_its_encoder() {
        let quality = at(ShareResolution::P720);
        let rig = Rig::start(quality, pick_first);
        assert_eq!(rig.next(), encoded(&first_monitor(), quality));

        for cursor in [ShareCursor::Hidden, ShareCursor::Shown, ShareCursor::Hidden] {
            rig.capture.set_quality(ShareQuality { cursor, ..quality });
        }
        sleep(IDLE_HELD).await;

        assert!(
            rig.reported.try_recv().is_err(),
            "the encoder was opened again, or the share ended"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_monitor_picked_again_is_captured() {
        let rig = Rig::start(at(ShareResolution::P720), pick_first);
        rig.next();

        rig.capture.pick_again();

        assert_eq!(rig.next(), encoded(&first_monitor(), at(ShareResolution::P720)));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session"]
    async fn a_picker_closed_with_nothing_picked_was_ended_by_the_person() {
        let rig = Rig::start(at(ShareResolution::P720), drop);

        assert_eq!(rig.next(), Reported::Ended(CaptureEnd::ByPerson));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session"]
    async fn the_picker_is_offered_each_monitor_with_a_picture() {
        let (offered, offers) = channel();
        let _rig = Rig::start(at(ShareResolution::P720), move |request| {
            let thumbnails = request
                .thumbnails()
                .borrow()
                .monitors
                .iter()
                .map(Option::is_some)
                .collect::<Vec<_>>();
            drop(offered.send((request.offer().monitors.clone(), thumbnails)));
        });

        let (monitors, thumbnails) = offers.recv_timeout(WAIT).unwrap();

        assert_eq!(monitors, Display::open().unwrap().monitors().unwrap());
        assert_eq!(thumbnails, vec![true; monitors.len()]);
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session"]
    async fn the_windows_offered_have_titles_and_none_is_this_process() {
        let (offered, offers) = channel();
        let _rig = Rig::start(at(ShareResolution::P720), move |request| {
            drop(offered.send(request.offer().windows.clone()));
        });

        let windows = offers.recv_timeout(WAIT).unwrap();

        let display = Display::open().unwrap();
        for window in windows {
            assert_ne!(window.title.trim(), "");
            let pid = display
                .conn
                .get_property(false, window.id, display.atoms._NET_WM_PID, AtomEnum::CARDINAL, 0, 1)
                .unwrap()
                .reply()
                .unwrap()
                .value32()
                .and_then(|mut pid| pid.next());
            assert_ne!(pid, Some(process::id()), "{}", window.title);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_covered_window_is_shared_with_its_own_picture() {
        let windows = Windows::new();
        let shared = windows.make(windows.root.root, (256, 256), windows.root.white_pixel);
        let _cover = windows.make(windows.root.root, (256, 256), windows.root.black_pixel);
        let rig = Rig::start(at(ShareResolution::P720), pick_window(shared));

        assert_eq!(rig.next(), encoded_window(256, 256, at(ShareResolution::P720)));
        wait_for_corner(&rig.feed, |luma| luma > 200).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_window_with_an_alpha_channel_is_shared() {
        let windows = Windows::new();
        let visual = windows
            .root
            .allowed_depths
            .iter()
            .filter(|depth| depth.depth == 32)
            .flat_map(|depth| &depth.visuals)
            .find(|visual| visual.class == VisualClass::TRUE_COLOR)
            .expect("a 32-bit visual")
            .visual_id;
        let colormap = windows.conn.generate_id().unwrap();
        windows
            .conn
            .create_colormap(ColormapAlloc::NONE, colormap, windows.root.root, visual)
            .unwrap();
        let shared = windows.make_on(windows.root.root, (256, 256), 0xffff_ffff, (32, visual, colormap));
        let rig = Rig::start(at(ShareResolution::P720), pick_window(shared));

        rig.next();
        wait_for_corner(&rig.feed, |luma| luma > 200).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_resized_window_is_captured_at_its_new_size_once_settled() {
        let windows = Windows::new();
        let shared = windows.make(windows.root.root, (640, 360), windows.root.white_pixel);
        let quality = at(ShareResolution::P720);
        let rig = Rig::start(quality, pick_window(shared));
        assert_eq!(rig.next(), encoded_window(640, 360, quality));

        for width in [700, 760, 800] {
            windows
                .conn
                .configure_window(shared, &ConfigureWindowAux::new().width(width).height(450))
                .unwrap();
            windows.conn.flush().unwrap();
            sleep(Duration::from_millis(50)).await;
        }

        assert_eq!(rig.next(), encoded_window(800, 450, quality));
        assert!(
            rig.reported.try_recv().is_err(),
            "a size before it settled was captured"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_window_whose_frame_is_hidden_keeps_its_last_picture_until_shown() {
        let windows = Windows::new();
        let frame = windows.make(windows.root.root, (256, 256), windows.root.black_pixel);
        let shared = windows.make(frame, (256, 256), windows.root.white_pixel);
        let rig = Rig::start(at(ShareResolution::P720), pick_window(shared));
        rig.next();
        wait_for_corner(&rig.feed, |luma| luma > 200).await;

        windows.conn.unmap_window(frame).unwrap();
        windows.conn.flush().unwrap();
        sleep(IDLE_HELD).await;

        assert!(corner_luma(&rig.feed, 32).is_some_and(|luma| luma > 200));
        windows.conn.map_window(frame).unwrap();
        windows.fill(shared, windows.root.black_pixel);
        wait_for_corner(&rig.feed, |luma| luma < 50).await;
        assert!(rig.reported.try_recv().is_err(), "the capture reported more");
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_shared_window_is_reported_by_its_title_off_screen_while_its_frame_is_hidden() {
        let windows = Windows::new();
        let frame = windows.make(windows.root.root, (256, 256), windows.root.black_pixel);
        let shared = windows.make(frame, (256, 256), windows.root.white_pixel);
        let rig = Rig::start(at(ShareResolution::P720), pick_window(shared));
        let window = |on_screen| ShareShowing {
            content: SharedContent::Window {
                title: "a test window".to_owned(),
                on_screen,
            },
            source_fits: true,
        };
        assert_eq!(rig.next_showing(), window(true));

        windows.conn.unmap_window(frame).unwrap();
        windows.conn.flush().unwrap();
        assert_eq!(rig.next_showing(), window(false));

        windows.conn.map_window(frame).unwrap();
        windows.conn.flush().unwrap();
        assert_eq!(rig.next_showing(), window(true));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn a_closed_window_ends_the_share_by_the_person() {
        let windows = Windows::new();
        let shared = windows.make(windows.root.root, (256, 256), windows.root.white_pixel);
        let rig = Rig::start(at(ShareResolution::P720), pick_window(shared));
        rig.next();

        windows.conn.destroy_window(shared).unwrap();
        windows.conn.flush().unwrap();

        assert_eq!(rig.next(), Reported::Ended(CaptureEnd::ByPerson));
    }

    /// Answers a pick with whichever window is focused.
    fn pick_focused(request: PickRequest) {
        request.pick(ShareTarget::FocusedWindow);
    }

    /// What a share that follows the focus says it shows: `title`, on
    /// screen or not.
    fn focused(title: &str, on_screen: bool) -> ShareShowing {
        ShareShowing {
            content: SharedContent::FocusedWindow {
                title: title.to_owned(),
                on_screen,
            },
            source_fits: true,
        }
    }

    /// The root's focus as the test sets it, put back as it was when the
    /// test is done. Tests that set it run one at a time.
    struct Focus<'windows> {
        windows: &'windows Windows,
        active: Atom,
        was: Option<Vec<u32>>,
    }

    impl<'windows> Focus<'windows> {
        fn take(windows: &'windows Windows) -> Self {
            let active = windows.atom("_NET_ACTIVE_WINDOW");
            let was = windows
                .conn
                .get_property(false, windows.root.root, active, AtomEnum::WINDOW, 0, 1)
                .unwrap()
                .reply()
                .unwrap()
                .value32()
                .map(Iterator::collect);
            Self { windows, active, was }
        }

        /// Says `window` has the focus, as a window manager does.
        fn give(&self, window: Window) {
            self.windows
                .conn
                .change_property32(
                    PropMode::REPLACE,
                    self.windows.root.root,
                    self.active,
                    AtomEnum::WINDOW,
                    &[window],
                )
                .unwrap();
            self.windows.conn.flush().unwrap();
        }
    }

    impl Drop for Focus<'_> {
        fn drop(&mut self) {
            let (conn, root) = (&self.windows.conn, self.windows.root.root);
            match &self.was {
                Some(was) => drop(conn.change_property32(PropMode::REPLACE, root, self.active, AtomEnum::WINDOW, was)),
                None => drop(conn.delete_property(root, self.active)),
            }
            drop(conn.flush());
        }
    }

    impl Windows {
        fn atom(&self, name: &str) -> Atom {
            self.conn
                .intern_atom(false, name.as_bytes())
                .unwrap()
                .reply()
                .unwrap()
                .atom
        }

        /// A window like [`Self::make`]'s, titled `title`.
        fn titled(&self, title: &str, size: (u16, u16)) -> Window {
            let window = self.make(self.root.root, size, self.root.white_pixel);
            let (name, utf8) = (self.atom("_NET_WM_NAME"), self.atom("UTF8_STRING"));
            self.conn
                .change_property8(PropMode::REPLACE, window, name, utf8, title.as_bytes())
                .unwrap();
            self.conn.flush().unwrap();
            window
        }

        /// A window of this process, as Loaf's own are.
        fn own(&self) -> Window {
            let window = self.titled("Loaf Chat", (64, 64));
            let pid = self.atom("_NET_WM_PID");
            self.conn
                .change_property32(PropMode::REPLACE, window, pid, AtomEnum::CARDINAL, &[process::id()])
                .unwrap();
            self.conn.flush().unwrap();
            window
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn the_focused_window_share_starts_at_the_first_window_focused_that_isnt_loafs() {
        let quality = at(ShareResolution::P720);
        let windows = Windows::new();
        let focus = Focus::take(&windows);
        focus.give(windows.own());
        let rig = Rig::start(quality, pick_focused);

        sleep(IDLE_HELD).await;
        assert!(rig.reported.try_recv().is_err(), "the share started at Loaf's window");
        focus.give(windows.titled("first", (320, 240)));

        assert_eq!(rig.next(), encoded_window(320, 240, quality));
        assert_eq!(rig.next_showing(), focused("first", true));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn the_focused_window_share_moves_to_the_window_focused_next() {
        let quality = at(ShareResolution::P720);
        let windows = Windows::new();
        let focus = Focus::take(&windows);
        focus.give(windows.titled("first", (200, 100)));
        let rig = Rig::start(quality, pick_focused);
        rig.next();
        rig.next_showing();

        focus.give(windows.titled("second", (300, 200)));

        assert_eq!(rig.next(), encoded_window(300, 200, quality));
        assert_eq!(rig.next_showing(), focused("second", true));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn the_focused_window_share_keeps_its_window_while_loaf_has_the_focus() {
        let windows = Windows::new();
        let focus = Focus::take(&windows);
        focus.give(windows.titled("first", (200, 100)));
        let rig = Rig::start(at(ShareResolution::P720), pick_focused);
        rig.next();
        rig.next_showing();

        focus.give(windows.own());

        sleep(IDLE_HELD).await;
        assert!(rig.reported.try_recv().is_err(), "the share moved to Loaf's window");
        assert!(rig.showing.try_recv().is_err(), "the share moved to Loaf's window");
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs an Xorg session and a VA-API GPU"]
    async fn the_focused_window_share_holds_a_closed_window_until_another_is_focused() {
        let quality = at(ShareResolution::P720);
        let windows = Windows::new();
        let focus = Focus::take(&windows);
        let first = windows.titled("first", (200, 100));
        focus.give(first);
        let rig = Rig::start(quality, pick_focused);
        rig.next();
        rig.next_showing();

        windows.conn.destroy_window(first).unwrap();
        windows.conn.flush().unwrap();

        assert_eq!(rig.next_showing(), focused("first", false));
        sleep(IDLE_HELD).await;
        assert!(rig.reported.try_recv().is_err(), "the share ended");
        focus.give(windows.titled("second", (300, 200)));
        assert_eq!(rig.next(), encoded_window(300, 200, quality));
        assert_eq!(rig.next_showing(), focused("second", true));
    }
}
