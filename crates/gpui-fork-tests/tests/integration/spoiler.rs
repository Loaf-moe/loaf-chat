//! gpui-base's `TextView` covers a spoiler (`<span data-mx-spoiler>`) with a
//! block of the style's spoiler color, its words painting no ink over it.

use alloc::sync::Arc;
use std::sync::Mutex;

use gpui::{
    Background, Bounds, Context, Hsla, IntoElement, Modifiers, PaintedSprite, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, TestAppContext, VisualTestContext, Window, div, point, px, rgb,
};
use gpui_base::{TextView, TextViewStyle};

use crate::glyphs::real_text;

/// The block over a spoiler, in a color nothing else in the view uses.
fn cover() -> Hsla {
    rgb(0x00_ff_00).into()
}

/// A view of `html`, its links reported to `clicked`.
struct Html {
    html: SharedString,
    clicked: Arc<Mutex<Vec<SharedString>>>,
}

impl Render for Html {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let clicked = Arc::clone(&self.clicked);
        div().w(px(400.0)).child(
            TextView::html("doc", self.html.clone())
                .style(TextViewStyle::default().with_spoiler(cover()))
                .on_link_click(move |url, _, _, _| clicked.lock().unwrap().push(url.clone())),
        )
    }
}

/// Opens a view of `html`, drawn, and returns it with the links it reports.
fn open<'cx>(cx: &'cx mut TestAppContext, html: &str) -> (&'cx mut VisualTestContext, Arc<Mutex<Vec<SharedString>>>) {
    cx.update(gpui_base::init);
    let clicked = Arc::default();
    let view = Html {
        html: html.to_owned().into(),
        clicked: Arc::clone(&clicked),
    };
    let (_, cx) = cx.add_window_view(move |_, _| view);
    cx.run_until_parked();
    (cx, clicked)
}

/// Where the window last painted a block of the cover color, in window
/// pixels.
#[expect(clippy::float_arithmetic, reason = "scaled pixels back to window pixels")]
fn covers(cx: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == Background::from(cover()))
            .map(|quad| {
                let bounds = quad.bounds;
                Bounds::new(
                    point(px(bounds.origin.x.0 / scale), px(bounds.origin.y.0 / scale)),
                    gpui::size(px(bounds.size.width.0 / scale), px(bounds.size.height.0 / scale)),
                )
            })
            .collect()
    })
}

#[gpui::test]
fn a_spoiler_is_covered_by_a_block_of_the_spoiler_color(cx: &mut TestAppContext) {
    let (cx, _) = open(cx, "<p>it was <span data-mx-spoiler>the butler</span> all along</p>");

    let covers = covers(cx);

    assert_eq!(covers.len(), 1, "{covers:?}");
    assert!(covers[0].size.width > px(0.0), "{covers:?}");
}

#[gpui::test]
fn a_span_that_is_no_spoiler_is_not_covered(cx: &mut TestAppContext) {
    let (cx, _) = open(
        cx,
        r##"<p>it was <span data-mx-color="#ff0000">the butler</span> all along</p>"##,
    );

    assert_eq!(covers(cx), []);
}

#[gpui::test]
fn a_link_in_a_spoiler_paints_no_underline(cx: &mut TestAppContext) {
    let (cx, _) = open(
        cx,
        r##"<p><a href="#spoiler-0"><span data-mx-spoiler>the butler</span></a></p>"##,
    );

    let underlines = cx.update(|window, _| window.painted_underlines());

    assert!(underlines.is_empty(), "{underlines:?}");
}

#[gpui::test]
fn a_click_on_a_covered_link_reports_the_link(cx: &mut TestAppContext) {
    let (cx, clicked) = open(
        cx,
        r##"<p><a href="#spoiler-0"><span data-mx-spoiler>the butler</span></a></p>"##,
    );
    let cover = covers(cx)[0];

    cx.simulate_click(cover.center(), Modifiers::none());

    assert_eq!(*clicked.lock().unwrap(), [SharedString::from("#spoiler-0")]);
}

/// Opens `html` with a real text system and checks that a cover was painted, that
/// no glyph inside it has ink, and that the words around it do.
fn assert_no_ink_over_the_cover(html: &str) {
    let mut cx = real_text();
    let (cx, _) = open(&mut cx, html);

    let (blocks, sprites) = cx.update(|window, _| {
        let blocks: Vec<_> = window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == Background::from(cover()))
            .map(|quad| quad.bounds)
            .collect();
        (blocks, window.painted_sprites())
    });
    let (covered, around): (Vec<PaintedSprite>, Vec<PaintedSprite>) = sprites
        .into_iter()
        .filter(|sprite| sprite.color.a > 0.0)
        .partition(|sprite| blocks.iter().any(|block| block.contains(&sprite.bounds.center())));

    assert!(!blocks.is_empty(), "the spoiler is covered");
    assert_eq!(covered, []);
    assert!(!around.is_empty(), "the words around the spoiler paint");
}

#[test]
fn a_spoilers_words_paint_no_ink_over_its_cover() {
    assert_no_ink_over_the_cover("<p>it was <span data-mx-spoiler>the butler</span> all along</p>");
}

#[test]
fn a_link_spoilers_words_paint_no_ink_over_its_cover() {
    assert_no_ink_over_the_cover(r##"<p>it was <a href="#spoiler-0"><span data-mx-spoiler>the butler</span></a></p>"##);
}
