//! gpui-base's `TextView` draws a link inside a name (`<span data-name>`)
//! in the style's foreground, with no underline, still clickable.

use alloc::sync::Arc;
use std::sync::Mutex;

use gpui::{
    Context, Hsla, IntoElement, Modifiers, ParentElement as _, Render, SharedString, Styled as _, TestAppContext,
    VisualTestContext, Window, div, px, rgb,
};
use gpui_base::{TextView, TextViewStyle};

use crate::glyphs::real_text;

/// The words' ink.
fn ink() -> Hsla {
    rgb(0x00_00_ff).into()
}

/// A link's ink.
fn link() -> Hsla {
    rgb(0xff_00_00).into()
}

/// A view of the HTML `source`, its links reported to `clicked`.
struct Html {
    source: SharedString,
    clicked: Arc<Mutex<Vec<SharedString>>>,
}

impl Render for Html {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let clicked = Arc::clone(&self.clicked);
        let style = TextViewStyle::default().with_foreground(ink()).with_link(link());
        div().w(px(400.0)).child(
            TextView::html("doc", self.source.clone())
                .style(style)
                .on_link_click(move |url, _, _, _| clicked.lock().unwrap().push(url.clone())),
        )
    }
}

/// A drawn view of `html`, and the links it reports.
fn open<'cx>(cx: &'cx mut TestAppContext, html: &str) -> (&'cx mut VisualTestContext, Arc<Mutex<Vec<SharedString>>>) {
    cx.update(gpui_base::init);
    let clicked = Arc::default();
    let view = Html {
        source: html.to_owned().into(),
        clicked: Arc::clone(&clicked),
    };
    let (_, cx) = cx.add_window_view(move |_, _| view);
    cx.run_until_parked();
    (cx, clicked)
}

/// How many glyphs the window last painted in `color`.
fn inked(cx: &mut VisualTestContext, color: Hsla) -> usize {
    cx.update(|window, _| window.painted_sprites())
        .into_iter()
        .filter(|sprite| sprite.color == color)
        .count()
}

#[test]
fn a_linked_name_paints_in_the_ink_of_the_words_around_it() {
    let mut cx = real_text();
    let (cx, _) = open(
        &mut cx,
        r##"<p><span data-name><a href="#mika">Mika</a></span> waves <a href="#x">here</a></p>"##,
    );

    assert_eq!(inked(cx, ink()), "Mikawaves".len());
    assert_eq!(inked(cx, link()), "here".len());
}

#[test]
fn a_linked_name_paints_no_underline() {
    let mut cx = real_text();
    let (cx, _) = open(
        &mut cx,
        r##"<p><span data-name><a href="#mika">Mika</a></span> waves</p>"##,
    );

    let underlines = cx.update(|window, _| window.painted_underlines());

    assert_eq!(underlines.len(), 0, "{underlines:?}");
}

#[test]
fn a_click_on_a_linked_name_reports_its_link() {
    let mut cx = real_text();
    let (cx, clicked) = open(
        &mut cx,
        r##"<p><span data-name><a href="#mika">Mika</a></span> waves</p>"##,
    );
    let first = cx
        .update(|window, _| window.painted_sprites())
        .into_iter()
        .next()
        .expect("a glyph");
    let scale = cx.update(|window, _| window.scale_factor());
    let centre = first.bounds.center();

    cx.simulate_click(
        gpui::point(px(centre.x.0 / scale), px(centre.y.0 / scale)),
        Modifiers::none(),
    );

    assert_eq!(*clicked.lock().unwrap(), [SharedString::from("#mika")]);
}

#[test]
fn a_name_inside_a_spoiler_stays_covered() {
    let mut cx = real_text();
    let (cx, _) = open(
        &mut cx,
        r##"<p>hi <span data-mx-spoiler><span data-name><a href="#mika">Mika</a></span></span></p>"##,
    );

    let shown = cx
        .update(|window, _| window.painted_sprites())
        .into_iter()
        .filter(|sprite| sprite.color.a > 0.0)
        .count();

    assert_eq!(shown, "hi".len());
}
