//! A picture showing an animated image plays it; under reduced motion only
//! while the pointer is over it.

use alloc::rc::Rc;
use alloc::sync::Arc;
use core::cell::Cell;
use core::iter;
use core::time::Duration;

use gpui::{
    Context, IntoElement, Modifiers, Render, RenderImage, TestAppContext, VisualTestContext, Window, WindowAppearance,
    point, px, size,
};
use image::{Delay, Frame, ImageBuffer, Rgba};
use loaf_desktop::ui::picture::{Picture, PictureState};
use loaf_desktop::ui::theme::Theme;

/// How long each frame of the test GIF shows.
const DELAY: Duration = Duration::from_millis(100);

/// A view showing a two-frame GIF in a 10×10 box at the window's corner,
/// counting the times it is drawn.
struct Shown {
    /// The GIF.
    image: Arc<RenderImage>,
    /// The times the view has been drawn.
    renders: Rc<Cell<usize>>,
}

impl Render for Shown {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get().saturating_add(1));
        Picture::new(
            "dog",
            size(px(10.0), px(10.0)),
            PictureState::Shown(Arc::clone(&self.image)),
        )
    }
}

/// Opens a focused window showing the GIF, motion reduced or not, the
/// pointer off it, and returns it with the count of its renders once it
/// has drawn.
fn open(cx: &mut TestAppContext, reduced: bool) -> (&mut VisualTestContext, Rc<Cell<usize>>) {
    cx.update(|cx| {
        cx.set_global(Theme::matcha().scheme(WindowAppearance::Light));
        cx.set_reduce_motion(reduced);
    });
    let frame = Frame::from_parts(
        ImageBuffer::from_pixel(1, 1, Rgba([0, 0, 0, 255])),
        0,
        0,
        Delay::from_saturating_duration(DELAY),
    );
    let image = Arc::new(RenderImage::new(iter::repeat_n(frame, 2).collect::<Vec<_>>()));
    let renders = Rc::new(Cell::new(0));
    let (_view, cx) = cx.add_window_view({
        let renders = Rc::clone(&renders);
        move |_, _| Shown { image, renders }
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    // The pointer starts at the window's corner, over the picture.
    point_at(cx, 50.0, 50.0);
    (cx, renders)
}

/// Moves the pointer to `(x, y)`.
fn point_at(cx: &mut VisualTestContext, x: f32, y: f32) {
    cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::none());
    cx.run_until_parked();
}

/// Waits `time`, returning how many times the view drew meanwhile.
fn drawn_over(cx: &mut VisualTestContext, renders: &Cell<usize>, time: Duration) -> usize {
    let before = renders.get();
    cx.executor().advance_clock(time);
    cx.run_until_parked();
    renders.get().saturating_sub(before)
}

#[gpui::test]
fn a_shown_gif_redraws_when_its_frames_delay_ends(cx: &mut TestAppContext) {
    let (cx, renders) = open(cx, false);

    let early = drawn_over(cx, &renders, DELAY.saturating_sub(Duration::from_millis(1)));
    let due = drawn_over(cx, &renders, Duration::from_millis(1));

    assert_eq!((early, due), (0, 1));
}

#[gpui::test]
fn under_reduced_motion_a_gif_holds_still(cx: &mut TestAppContext) {
    let (cx, renders) = open(cx, true);

    assert_eq!(drawn_over(cx, &renders, Duration::from_secs(1)), 0);
}

#[gpui::test]
fn under_reduced_motion_a_hovered_gif_plays(cx: &mut TestAppContext) {
    let (cx, renders) = open(cx, true);
    point_at(cx, 5.0, 5.0);

    assert_eq!(drawn_over(cx, &renders, DELAY), 1);
}

#[gpui::test]
fn under_reduced_motion_a_gif_stops_once_the_pointer_leaves(cx: &mut TestAppContext) {
    let (cx, renders) = open(cx, true);
    point_at(cx, 5.0, 5.0);
    point_at(cx, 50.0, 50.0);
    // The wake asked for while hovered still comes once.
    drawn_over(cx, &renders, DELAY);

    assert_eq!(drawn_over(cx, &renders, Duration::from_secs(1)), 0);
}

#[gpui::test]
fn with_full_motion_pointing_at_a_gif_draws_nothing_more(cx: &mut TestAppContext) {
    let (cx, renders) = open(cx, false);
    let before = renders.get();

    point_at(cx, 5.0, 5.0);

    assert_eq!(renders.get(), before);
}
