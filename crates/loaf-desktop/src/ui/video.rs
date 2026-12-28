//! Moving pictures: a feed that a producer of frames writes its newest
//! frame into from any thread, and the element that draws a feed. A camera,
//! a call's track or a played file is shown by writing into a
//! [`VideoFeed`] and adding a [`Video`].

#[cfg(target_os = "linux")]
use alloc::sync::Arc;
#[cfg(target_os = "linux")]
use core::sync::atomic::AtomicBool;
use core::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_os = "linux")]
use gpui::GpuSpecs;
use gpui::{
    App, Context, ElementId, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Pixels, RenderOnce,
    Styled as _, SurfaceSource, Task, Window, div, px, surface,
};
use tokio::sync::watch;

/// The newest frame of one moving picture. Clones are the same feed.
#[derive(Clone, Debug)]
pub struct VideoFeed {
    /// Tells this feed from every other.
    id: u64,
    /// The newest frame; `None` until the first is shown.
    newest: watch::Sender<Option<SurfaceSource>>,
    /// Whether the feed's pictures are drawn from GPU buffers.
    #[cfg(target_os = "linux")]
    gpu_buffers: GpuBuffers,
}

/// Whether a feed's pictures are drawn from the GPU buffers they were
/// decoded into. Clones share the answer, between the feed and the
/// pictures made for it.
#[cfg(target_os = "linux")]
#[derive(Clone, Debug, Default)]
pub(crate) struct GpuBuffers(Arc<GpuBufferUse>);

/// What is known of a feed's renderer and GPU buffers.
#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
struct GpuBufferUse {
    /// Whether the renderer of the window the feed is drawn in draws
    /// pictures from GPU buffers; false until the feed is drawn.
    renderer_imports: AtomicBool,
    /// Whether that renderer couldn't import a buffer of the feed's.
    has_failed: AtomicBool,
}

#[cfg(target_os = "linux")]
impl GpuBuffers {
    /// Whether pictures in GPU buffers are drawn: the renderer draws
    /// them, and has imported every one of the feed's so far.
    fn are_drawn(&self) -> bool {
        self.0.renderer_imports.load(Ordering::Relaxed) && !self.0.has_failed.load(Ordering::Relaxed)
    }

    /// Ends the feed's use of GPU buffers, after the renderer couldn't
    /// import one: its pictures come from memory from now on.
    pub(crate) fn mark_not_imported(&self) {
        self.0.has_failed.store(true, Ordering::Relaxed);
    }
}

impl Default for VideoFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoFeed {
    /// A feed with no frame yet.
    #[must_use]
    pub fn new() -> Self {
        /// The next feed's id.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            newest: watch::Sender::new(None),
            #[cfg(target_os = "linux")]
            gpu_buffers: GpuBuffers::default(),
        }
    }

    /// Makes `frame` the feed's newest, from any thread; every [`Video`] of
    /// the feed draws it on the window's next frame. The frame's pixels are
    /// shared, never copied.
    pub fn show(&self, frame: impl Into<SurfaceSource>) {
        self.newest.send_replace(Some(frame.into()));
    }

    /// Takes the feed's frame away, from any thread: every [`Video`] of
    /// the feed draws nothing until the next frame is shown.
    pub fn clear(&self) {
        self.newest.send_replace(None);
    }

    /// Whether the feed has a frame to draw.
    #[must_use]
    pub fn has_frame(&self) -> bool {
        self.newest.borrow().is_some()
    }

    /// The newest frame; `None` until the first is shown.
    #[must_use]
    pub fn latest(&self) -> Option<SurfaceSource> {
        self.newest.borrow().clone()
    }

    /// Whether a frame that is a picture in a GPU buffer is drawn: the
    /// feed is drawn in a window whose renderer imports such buffers.
    /// What makes the feed's frames asks, from any thread.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn is_drawn_from_gpu_buffers(&self) -> bool {
        self.gpu_buffers.are_drawn()
    }

    /// The feed's use of GPU buffers, for the pictures made for it.
    #[cfg(target_os = "linux")]
    pub(crate) fn gpu_buffers(&self) -> GpuBuffers {
        self.gpu_buffers.clone()
    }

    /// Notes what the renderer that draws the feed draws pictures from:
    /// `renderer` is what the feed's window says of its GPU.
    #[cfg(target_os = "linux")]
    pub(crate) fn note_renderer(&self, renderer: Option<&GpuSpecs>) {
        let imports = renderer.is_some_and(|specs| specs.imports_gpu_buffers);
        self.gpu_buffers.0.renderer_imports.store(imports, Ordering::Relaxed);
    }
}

/// How a picture sits in a box of another shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// It covers the box; what doesn't fit is cut off.
    #[default]
    Fill,
    /// All of it shows, with the box's ground beside it.
    Fit,
}

impl From<Fit> for ObjectFit {
    fn from(fit: Fit) -> Self {
        match fit {
            Fit::Fill => Self::Cover,
            Fit::Fit => Self::Contain,
        }
    }
}

/// Draws a feed's newest frame over the whole of its box, and again each
/// time the feed is shown another. Draws nothing until the first frame.
#[derive(IntoElement)]
pub struct Video {
    /// The feed drawn.
    feed: VideoFeed,
    /// How the picture sits in the box.
    fit: Fit,
    /// Whether the picture is flipped left to right.
    mirrored: bool,
    /// The radius the picture's corners are cut to.
    corners: Pixels,
}

impl Video {
    /// The element that draws `feed`, filling its box.
    #[must_use]
    pub fn new(feed: VideoFeed) -> Self {
        Self {
            feed,
            fit: Fit::default(),
            mirrored: false,
            corners: px(0.0),
        }
    }

    /// How the picture sits in the box.
    #[must_use]
    pub const fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// Flips the picture left to right, as a mirror shows it.
    #[must_use]
    pub const fn mirrored(mut self, mirrored: bool) -> Self {
        self.mirrored = mirrored;
        self
    }

    /// Cuts the picture's corners to `radius`.
    #[must_use]
    pub const fn rounded(mut self, radius: Pixels) -> Self {
        self.corners = radius;
        self
    }
}

impl RenderOnce for Video {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Kept while this element is drawn: redraws the view it is in when
        // the feed gets a frame.
        let feed = self.feed.clone();
        window.use_keyed_state(
            ElementId::NamedInteger("video".into(), self.feed.id),
            cx,
            |window, cx| {
                #[cfg(target_os = "linux")]
                feed.note_renderer(window.gpu_specs().as_ref());
                #[cfg(not(target_os = "linux"))]
                let _: &mut Window = window;
                Redraw::new(&feed, cx)
            },
        );
        let picture = self.feed.latest().map(|frame| {
            let picture = surface(frame)
                .object_fit(self.fit.into())
                .mirrored(self.mirrored)
                .rounded(self.corners);
            div()
                .debug_selector(|| "video frame".to_owned())
                .size_full()
                .child(picture.size_full())
        });
        div().size_full().children(picture)
    }
}

/// Redraws the view a [`Video`] is in each time its feed gets a frame.
struct Redraw {
    /// Waits for the feed's frames.
    _waiting: Task<()>,
}

impl Redraw {
    /// Redraws on each frame `feed` is shown from now on.
    fn new(feed: &VideoFeed, cx: &mut Context<'_, Self>) -> Self {
        let mut newest = feed.newest.subscribe();
        Self {
            _waiting: cx.spawn(async move |redraw, cx| {
                // Ends with the feed's last clone, or with this element.
                while newest.changed().await.is_ok() {
                    if redraw.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::{grey_frame, themed_window};

    /// A feed's video in a box of 160 by 90.
    struct Screen(VideoFeed);

    impl Render for Screen {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
            div().w(px(160.0)).h(px(90.0)).child(Video::new(self.0.clone()))
        }
    }

    /// Opens a window that draws `feed`.
    fn open<'cx>(cx: &'cx mut TestAppContext, feed: &VideoFeed) -> &'cx mut VisualTestContext {
        let feed = feed.clone();
        let (_, cx) = themed_window(cx, WindowAppearance::Light, move |_, _| Screen(feed));
        cx.run_until_parked();
        cx
    }

    #[gpui::test]
    fn a_feed_with_no_frame_draws_nothing(cx: &mut TestAppContext) {
        let feed = VideoFeed::new();
        let cx = open(cx, &feed);

        assert_eq!(cx.debug_bounds("video frame"), None);
    }

    #[gpui::test]
    fn a_frame_shown_to_a_feed_is_drawn_over_the_whole_box(cx: &mut TestAppContext) {
        let feed = VideoFeed::new();
        let cx = open(cx, &feed);

        feed.show(grey_frame());
        cx.run_until_parked();

        let drawn = cx.debug_bounds("video frame").unwrap();
        assert_eq!((drawn.size.width, drawn.size.height), (px(160.0), px(90.0)));
    }

    #[gpui::test]
    fn a_feed_that_was_cleared_draws_nothing(cx: &mut TestAppContext) {
        let feed = VideoFeed::new();
        feed.show(grey_frame());
        let cx = open(cx, &feed);

        feed.clear();
        cx.run_until_parked();

        assert_eq!(cx.debug_bounds("video frame"), None);
    }

    #[gpui::test]
    fn a_frame_shown_before_the_video_is_drawn_shows_at_once(cx: &mut TestAppContext) {
        let feed = VideoFeed::new();
        feed.show(grey_frame());
        let cx = open(cx, &feed);

        assert!(cx.debug_bounds("video frame").is_some());
    }
}
