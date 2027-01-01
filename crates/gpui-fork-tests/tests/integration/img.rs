//! The fork's animated images: a playing image wakes the window when its
//! frame's delay ends, and not at every display refresh, and stops while
//! its window is hidden.

use alloc::rc::Rc;
use alloc::sync::Arc;
use core::cell::Cell;
use core::iter;
use core::time::Duration;

use gpui::{
    Context, ImageSource, IntoElement, Render, RenderImage, TestAppContext, Window, WindowHandle, WindowVisibility,
    img, prelude::*, px, size,
};
use image::{Delay, Frame, ImageBuffer, Rgba};

/// How long each frame of the test image shows.
const DELAY: Duration = Duration::from_millis(100);

/// A view drawing a two-frame image, counting the times it is drawn.
struct Playing {
    /// The image.
    image: Arc<RenderImage>,
    /// The times the view has been drawn.
    renders: Rc<Cell<usize>>,
    /// Whether the image is set to play, when it is.
    set: Option<bool>,
}

impl Render for Playing {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get().saturating_add(1));
        let image = img(ImageSource::Render(Arc::clone(&self.image)))
            .id("playing")
            .size(px(10.0));
        match self.set {
            Some(playing) => image.playing(playing),
            None => image,
        }
    }
}

/// Opens a window drawing the two-frame image, active as a focused one is,
/// and returns it with the count of its renders once it has drawn.
fn open(cx: &mut TestAppContext) -> (WindowHandle<Playing>, Rc<Cell<usize>>) {
    open_set(cx, None)
}

/// Opens the window as [`open`] does, the image set to play or not.
fn open_set(cx: &mut TestAppContext, playing: Option<bool>) -> (WindowHandle<Playing>, Rc<Cell<usize>>) {
    let frame = Frame::from_parts(
        ImageBuffer::from_pixel(1, 1, Rgba([0, 0, 0, 255])),
        0,
        0,
        Delay::from_saturating_duration(DELAY),
    );
    let image = Arc::new(RenderImage::new(iter::repeat_n(frame, 2).collect::<Vec<_>>()));
    let renders = Rc::new(Cell::new(0));
    let window = cx.open_window(size(px(100.0), px(100.0)), {
        let renders = Rc::clone(&renders);
        move |_, _| Playing {
            image,
            renders,
            set: playing,
        }
    });
    window.update(cx, |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    (window, renders)
}

#[gpui::test]
fn a_playing_image_asks_for_no_frame_at_each_refresh(cx: &mut TestAppContext) {
    let (window, _renders) = open(cx);

    let asked = window
        .update(cx, |_, window, cx| window.simulate_next_frame(cx))
        .unwrap();

    assert_eq!(asked, 0);
}

#[gpui::test]
fn a_playing_image_redraws_when_its_frames_delay_ends(cx: &mut TestAppContext) {
    let (_window, renders) = open(cx);
    let drawn = renders.get();

    cx.executor()
        .advance_clock(DELAY.saturating_sub(Duration::from_millis(1)));
    cx.run_until_parked();
    assert_eq!(renders.get(), drawn);

    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(renders.get(), drawn.saturating_add(1));
}

#[gpui::test]
fn an_image_held_still_under_reduced_motion_never_redraws(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_window, renders) = open(cx);
    let drawn = renders.get();

    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    assert_eq!(renders.get(), drawn);
}

#[gpui::test]
fn an_image_in_a_window_that_loses_focus_stops_redrawing(cx: &mut TestAppContext) {
    let (_window, renders) = open(cx);
    // Another window taking the focus.
    open(cx);
    let drawn = renders.get();

    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    assert_eq!(renders.get(), drawn);
}

#[gpui::test]
fn an_image_in_a_hidden_window_stops_redrawing(cx: &mut TestAppContext) {
    let (window, renders) = open(cx);
    cx.simulate_window_visibility_change(window.into(), WindowVisibility::Hidden);
    // The wake asked for before hiding still comes once.
    cx.executor().advance_clock(DELAY);
    cx.run_until_parked();
    let drawn = renders.get();

    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    assert_eq!(renders.get(), drawn);
}

#[gpui::test]
fn an_image_in_a_window_shown_again_plays_on(cx: &mut TestAppContext) {
    let (window, renders) = open(cx);
    cx.simulate_window_visibility_change(window.into(), WindowVisibility::Hidden);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let hidden = renders.get();

    cx.simulate_window_visibility_change(window.into(), WindowVisibility::Visible);
    cx.run_until_parked();
    let shown = renders.get();
    cx.executor().advance_clock(DELAY);
    cx.run_until_parked();

    assert_eq!(
        (shown, renders.get()),
        (hidden.saturating_add(1), hidden.saturating_add(2))
    );
}

#[gpui::test]
fn an_image_set_playing_plays_under_reduced_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_window, renders) = open_set(cx, Some(true));
    let drawn = renders.get();

    cx.executor().advance_clock(DELAY);
    cx.run_until_parked();

    assert_eq!(renders.get(), drawn.saturating_add(1));
}

#[gpui::test]
fn an_image_set_still_holds_still_with_full_motion(cx: &mut TestAppContext) {
    let (_window, renders) = open_set(cx, Some(false));
    let drawn = renders.get();

    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    assert_eq!(renders.get(), drawn);
}
