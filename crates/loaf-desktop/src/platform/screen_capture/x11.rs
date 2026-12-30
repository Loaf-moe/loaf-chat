//! Xorg: a monitor copied on the GPU into a pixmap whose buffer VA-API
//! encodes, only when the screen changed, with no copy through memory.

mod display;
mod grab;
mod pacing;
mod sizing;
mod thumbnails;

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
use loaf_core::calls::{ScreenSharing, ShareError, ShareQuality, ShareStep, Unshareable};
use tokio::io::unix::AsyncFd;
use tokio::runtime::Builder;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{sleep, sleep_until};
use x11rb::NONE;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::damage::{ConnectionExt as _, ReportLevel};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, Rectangle};

use self::display::{Display, Named as _, NotOpened, XError};
use self::grab::{CursorSpot, Grab};
use self::pacing::Next;
use super::picks::{AskedPick, Monitor, SharePicker, Thumbnails};
use super::{CaptureEnd, CaptureEvent, ShareOutput};
use crate::platform::media_engine::video_encoder::{EncodedSource, Encoding};
use crate::platform::pixels::{GpuPixels, Nv12Pixels};
use crate::ui::video::VideoFeed;

/// The sample rate a capture's sound would be reported at.
pub const SOUND_RATE: u32 = 48_000;
/// The channels a capture's sound would be reported in.
pub const SOUND_CHANNELS: u32 = 2;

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

/// A monitor captured into an encoder.
struct Shared {
    /// The monitor's pixmap.
    grab: Grab,
    /// Encodes its pictures.
    encoding: Encoding<Encoder, OpenEncoder>,
    /// The size its pictures are encoded at.
    encoded: Size,
    /// The fewest seconds between two frames.
    interval: Duration,
}

impl Shared {
    /// `grab`'s monitor encoded at `quality` on `display`'s GPU.
    fn new(display: &Display, grab: Grab, quality: ShareQuality) -> Result<Self, CaptureEnd> {
        let content = grab.picture().size();
        let config = sizing::encoder_config(content, quality).ok_or_else(|| {
            CaptureEnd::Failed(encoder_failure(
                ShareStep::Start,
                &format!("{} has no size the encoder takes", grab.monitor().output),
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
    /// The monitors changed.
    monitors_changed: bool,
}

/// The monitor and its frames as last sent.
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
    let Some(monitor) = ask(&display, picker, &mut commands).await? else {
        return Ok(());
    };
    let starting = |error: XError| CaptureEnd::Failed(error.at(ShareStep::Start));
    watch_screen(&display).map_err(starting)?;
    let source = ShareSource {
        frames: output.frames,
        keyframe_owed: AtomicBool::new(false),
    };
    let mut preview = Preview::open(&display, output.feed)?;
    let mut shared = Shared::new(&display, Grab::new(&display, monitor).map_err(starting)?, quality)?;
    report_size(on_event, shared.encoded);
    let socket = watch_socket(&display).map_err(|error| CaptureEnd::Failed(os_failure(&error)))?;
    let failed = |error: XError| CaptureEnd::Failed(error.at(ShareStep::Capture));
    let mut changes = Changes::default();
    let mut sent = Sent { at: None, cursor: None };
    let mut asking: Option<(Vec<Monitor>, AskedPick)> = None;
    loop {
        drain_events(&display, &mut shared, &mut changes).map_err(failed)?;
        if mem::take(&mut changes.monitors_changed) {
            match monitor_now(&display, shared.grab.monitor()).map_err(failed)? {
                MonitorNow::Same => {}
                MonitorNow::Changed(monitor) => {
                    shared = replace(&display, shared, monitor, quality, on_event)?;
                    sent.at = None;
                }
                MonitorNow::Unplugged => return Err(unplugged(shared.grab.monitor())),
            }
        }
        let moved = changes.damaged || changes.pointer_moved;
        let wake = match pacing::next(Instant::now(), sent.at, shared.interval, moved, source.wants_keyframe()) {
            Next::Send { idle } => {
                send_frame(
                    &display,
                    &mut shared,
                    &source,
                    &mut preview,
                    &mut changes,
                    &mut sent,
                    idle,
                )?;
                // The frame's requests may have read events in.
                continue;
            }
            Next::Wait(until) => until,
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
                    quality = chosen;
                    let monitor = shared.grab.monitor().clone();
                    shared = replace(&display, shared, monitor, quality, on_event)?;
                    sent.at = None;
                }
                Some(Command::PickAgain) => {
                    let monitors = display.monitors().map_err(|error| CaptureEnd::Failed(error.at(ShareStep::Pick)))?;
                    if let Some(asked) = picker.ask(monitors.clone(), thumbnails_of(&display, &monitors)) {
                        asking = Some((monitors, asked));
                    }
                }
            },
            answered = answer => {
                asking = None;
                // Nothing picked keeps what is shared.
                if let Some(monitor) = answered {
                    shared = replace(&display, shared, monitor, quality, on_event)?;
                    sent.at = None;
                }
            }
            () = sleep(THUMBNAIL_REFRESH), if is_asking => {
                if let Some((monitors, asked)) = &asking {
                    refresh_thumbnails(&display, monitors, asked);
                }
            }
            () = sleep_until(wake.into()) => {}
        }
    }
}

/// The capture's end when the X server couldn't be opened: `opening`.
fn unopened(opening: NotOpened) -> CaptureEnd {
    CaptureEnd::Failed(match opening {
        NotOpened::Refused(error) => error.at(ShareStep::Pick),
        NotOpened::NoX11Session | NotOpened::Missing(_) | NotOpened::NoGpu => ShareError::Unavailable,
    })
}

/// Sends a frame of what `shared` captures: copied again when the screen
/// or the cursor changed, else the last copy again for a keyframe asked
/// for or, once `idle` long, to show the share is still there.
fn send_frame(
    display: &Display,
    shared: &mut Shared,
    source: &ShareSource,
    preview: &mut Preview,
    changes: &mut Changes,
    sent: &mut Sent,
    idle: bool,
) -> Result<(), CaptureEnd> {
    let failed = |error: XError| CaptureEnd::Failed(error.at(ShareStep::Capture));
    let now = Instant::now();
    let cursor = shared.grab.cursor_spot(display).map_err(failed)?;
    let copy = changes.damaged || cursor != sent.cursor || sent.at.is_none();
    changes.damaged = false;
    changes.pointer_moved = false;
    if !(copy || idle || source.wants_keyframe()) {
        return Ok(());
    }
    if copy {
        // Damage from here on is reported again.
        display
            .conn
            .damage_subtract(display.damage, NONE, NONE)
            .named("DamageSubtract")
            .map_err(failed)?;
        shared.grab.take(display, cursor).map_err(failed)?;
    }
    let picture = CapturedPicture::GpuRgb(shared.grab.picture().clone());
    shared
        .encoding
        .encode(&picture, source)
        .map_err(|error| CaptureEnd::Failed(encoder_failure(ShareStep::Capture, &error)))?;
    if copy && let Some(size) = sizing::preview_size(shared.encoded) {
        preview.show(shared.grab.picture(), size, now);
    }
    *sent = Sent { at: Some(now), cursor };
    Ok(())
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

/// `shared` replaced by `monitor` captured at `quality`, its size
/// reported.
fn replace(
    display: &Display,
    shared: Shared,
    monitor: Monitor,
    quality: ShareQuality,
    on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync),
) -> Result<Shared, CaptureEnd> {
    let failed = |error: XError| CaptureEnd::Failed(error.at(ShareStep::Capture));
    shared.grab.free(display).map_err(failed)?;
    let replaced = Shared::new(display, Grab::new(display, monitor).map_err(failed)?, quality)?;
    report_size(on_event, replaced.encoded);
    Ok(replaced)
}

/// Asks the person through `picker` which monitor to share, keeping the
/// thumbnails current until they answer; `None` when the capture was
/// dropped meanwhile.
///
/// # Errors
///
/// [`CaptureEnd::ByPerson`] when nothing was picked; a failure when the
/// monitors couldn't be listed.
async fn ask(
    display: &Display,
    picker: &SharePicker,
    commands: &mut UnboundedReceiver<Command>,
) -> Result<Option<Monitor>, CaptureEnd> {
    let monitors = display
        .monitors()
        .map_err(|error| CaptureEnd::Failed(error.at(ShareStep::Pick)))?;
    let Some(mut asked) = picker.ask(monitors.clone(), thumbnails_of(display, &monitors)) else {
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
            () = sleep(THUMBNAIL_REFRESH) => refresh_thumbnails(display, &monitors, &asked),
        }
    }
}

/// The thumbnails of `monitors`. Ones that can't be taken are logged: the
/// picker shows the monitors without them.
fn thumbnails_of(display: &Display, monitors: &[Monitor]) -> Thumbnails {
    thumbnails::take(display, monitors).unwrap_or_else(|error| {
        tracing::warn!(?error, "the picker's thumbnails weren't taken");
        Thumbnails(vec![None; monitors.len()])
    })
}

/// Takes the monitors' thumbnails again for an open request.
fn refresh_thumbnails(display: &Display, monitors: &[Monitor], asked: &AskedPick) {
    // A request that was answered meanwhile takes none.
    drop(asked.thumbnails.send(thumbnails_of(display, monitors)));
}

/// Reports the size the share is encoded at.
fn report_size(on_event: &(dyn for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync), size: Size) {
    on_event(CaptureEvent::Sized {
        width: size.width(),
        height: size.height(),
    });
}

/// Asks the server to report what the capture waits on: the screen's
/// changes, the pointer's moves, the cursor's image and the monitors.
fn watch_screen(display: &Display) -> Result<(), XError> {
    let conn = &display.conn;
    conn.damage_create(display.damage, display.root, ReportLevel::NON_EMPTY)
        .named("DamageCreate")?;
    conn.xfixes_select_cursor_input(display.root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)
        .named("XFixesSelectCursorInput")?;
    conn.randr_select_input(display.root, randr::NotifyMask::SCREEN_CHANGE)
        .named("RRSelectInput")?;
    conn.xinput_xi_select_events(
        display.root,
        &[xinput::EventMask {
            deviceid: xinput::Device::ALL_MASTER.into(),
            mask: vec![xinput::XIEventMask::RAW_MOTION],
        }],
    )
    .named("XISelectEvents")?;
    conn.flush().named("Flush")?;
    Ok(())
}

/// Reads every event the server sent, noting what they change.
fn drain_events(display: &Display, shared: &mut Shared, changes: &mut Changes) -> Result<(), XError> {
    let monitor = shared.grab.monitor();
    let area = Rectangle {
        x: monitor.x,
        y: monitor.y,
        width: monitor.width,
        height: monitor.height,
    };
    let mut rearm = false;
    while let Some(event) = display.conn.poll_for_event().named("PollForEvent")? {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "the server sends only what was asked for, and more of it is ignored"
        )]
        match event {
            Event::DamageNotify(notify) => {
                rearm = true;
                changes.damaged |= overlaps(notify.area, area);
            }
            Event::XinputRawMotion(_) => changes.pointer_moved = true,
            Event::XfixesCursorNotify(_) => {
                shared.grab.cursor_changed();
                changes.pointer_moved = true;
            }
            Event::RandrScreenChangeNotify(_) => changes.monitors_changed = true,
            Event::Error(error) => return Err(XError::refused("a request", &error)),
            _ => {}
        }
    }
    // Damage elsewhere on the screen is let go, so the next change here
    // is reported.
    if rearm && !changes.damaged {
        display
            .conn
            .damage_subtract(display.damage, NONE, NONE)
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
    use std::sync::mpsc::{Receiver, channel};

    use gpui::VideoPixels;
    use livekit::webrtc::video_source::VideoResolution;
    use loaf_core::calls::{ShareFrameRate, ShareResolution};

    use super::*;
    use x11rb::protocol::xproto::{ChangeWindowAttributesAux, CreateWindowAux, WindowClass};

    use crate::platform::screen_capture::picks::share_picks;

    /// How long a capture gets to do what a test waits for.
    const WAIT: Duration = Duration::from_secs(10);

    /// A quality of `resolution` at 30 frames a second.
    fn at(resolution: ShareResolution) -> ShareQuality {
        ShareQuality {
            resolution,
            frame_rate: ShareFrameRate::Fps30,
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
                    CaptureEvent::Frame(_) | CaptureEvent::Sound(_) => return,
                };
                drop(report.send(reported));
            });
            Self {
                capture,
                reported,
                feed,
            }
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
        let first = request.monitors().first().unwrap().clone();
        request.pick(first);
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
    async fn another_quality_is_captured_at_its_size() {
        let rig = Rig::start(at(ShareResolution::P720), pick_first);
        rig.next();

        rig.capture.set_quality(at(ShareResolution::P1080));

        assert_eq!(rig.next(), encoded(&first_monitor(), at(ShareResolution::P1080)));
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
                .0
                .iter()
                .map(Option::is_some)
                .collect::<Vec<_>>();
            drop(offered.send((request.monitors().to_vec(), thumbnails)));
        });

        let (monitors, thumbnails) = offers.recv_timeout(WAIT).unwrap();

        assert_eq!(monitors, Display::open().unwrap().monitors().unwrap());
        assert_eq!(thumbnails, vec![true; monitors.len()]);
    }
}
