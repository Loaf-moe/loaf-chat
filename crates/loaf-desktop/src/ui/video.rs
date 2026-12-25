//! Moving pictures: a feed that a producer of frames writes its newest
//! frame into from any thread, and the element that draws a feed. A camera,
//! a call's track or a played file is shown by writing into a
//! [`VideoFeed`] and adding a [`Video`].

use core::sync::atomic::{AtomicU64, Ordering};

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

    /// The newest frame; `None` until the first is shown.
    #[must_use]
    pub fn latest(&self) -> Option<SurfaceSource> {
        self.newest.borrow().clone()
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
}

impl Video {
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
        window.use_keyed_state(ElementId::NamedInteger("video".into(), self.feed.id), cx, |_, cx| {
            Redraw::new(&feed, cx)
        });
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
    use alloc::sync::Arc;

    use gpui::{
        I420Planes, Render, TestAppContext, VideoRotation, VideoStream, VisualTestContext, WindowAppearance, YuvMatrix,
        YuvRange,
    };

    use super::*;
    use crate::test_support::themed_window;

    /// A grey picture of four pixels.
    struct Grey;

    impl I420Planes for Grey {
        fn width(&self) -> u32 {
            2
        }

        fn height(&self) -> u32 {
            2
        }

        fn plane(&self, index: usize) -> (&[u8], u32) {
            if index == 0 { (&[128; 4], 2) } else { (&[128; 1], 1) }
        }
    }

    /// One frame of a grey picture.
    fn frame() -> SurfaceSource {
        VideoStream::new()
            .frame(Arc::new(Grey), YuvMatrix::Bt709, YuvRange::Limited, VideoRotation::None)
            .unwrap()
            .into()
    }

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

        feed.show(frame());
        cx.run_until_parked();

        let drawn = cx.debug_bounds("video frame").unwrap();
        assert_eq!((drawn.size.width, drawn.size.height), (px(160.0), px(90.0)));
    }

    #[gpui::test]
    fn a_feed_that_was_cleared_draws_nothing(cx: &mut TestAppContext) {
        let feed = VideoFeed::new();
        feed.show(frame());
        let cx = open(cx, &feed);

        feed.clear();
        cx.run_until_parked();

        assert_eq!(cx.debug_bounds("video frame"), None);
    }

    #[gpui::test]
    fn a_frame_shown_before_the_video_is_drawn_shows_at_once(cx: &mut TestAppContext) {
        let feed = VideoFeed::new();
        feed.show(frame());
        let cx = open(cx, &feed);

        assert!(cx.debug_bounds("video frame").is_some());
    }
}
