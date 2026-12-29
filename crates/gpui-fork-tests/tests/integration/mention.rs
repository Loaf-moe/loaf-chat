//! gpui-base's `TextView` draws a mention (`<span data-mention>`) as a pill:
//! a rounded box of the style's mention background behind text in its colour,
//! and a mention of you (`data-mention="you"`) in its own style.

use alloc::sync::Arc;
use std::sync::Mutex;

use gpui::{
    Background, Bounds, Context, Hsla, IntoElement, Modifiers, ParentElement as _, Render, ScaledPixels, SharedString,
    StyleRefinement, Styled as _, TestAppContext, VisualTestContext, Window, div, px, rgb,
};
use gpui_base::{TextView, TextViewStyle};

use crate::glyphs::real_text;

/// A pill's background, in a colour nothing else in the view uses.
fn pill() -> Hsla {
    rgb(0x00_ff_00).into()
}

/// A pill's words.
fn pill_ink() -> Hsla {
    rgb(0xff_00_00).into()
}

/// A pill of you's background.
fn own_pill() -> Hsla {
    rgb(0xff_00_ff).into()
}

/// A pill of you's words.
fn own_ink() -> Hsla {
    rgb(0x00_ff_ff).into()
}

/// The words around it.
fn ink() -> Hsla {
    rgb(0x00_00_ff).into()
}

/// A view of the HTML `source`, its links reported to `clicked`, with a
/// style of its own for a mention of you when `own` says.
struct Html {
    source: SharedString,
    clicked: Arc<Mutex<Vec<SharedString>>>,
    own: bool,
}

impl Render for Html {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let clicked = Arc::clone(&self.clicked);
        let mut style = TextViewStyle::default()
            .with_foreground(ink())
            .with_mention_style(StyleRefinement::default().bg(pill()).text_color(pill_ink()));
        if self.own {
            style = style.with_own_mention_style(StyleRefinement::default().bg(own_pill()).text_color(own_ink()));
        }
        div().w(px(400.0)).child(
            TextView::html("doc", self.source.clone())
                .style(style)
                .on_link_click(move |url, _, _, _| clicked.lock().unwrap().push(url.clone())),
        )
    }
}

/// A drawn view of `html`, and the links it reports.
fn open<'cx>(cx: &'cx mut TestAppContext, html: &str) -> (&'cx mut VisualTestContext, Arc<Mutex<Vec<SharedString>>>) {
    open_styled(cx, html, true)
}

/// A drawn view of `html`, with a style for a mention of you when `own`
/// says, and the links it reports.
fn open_styled<'cx>(
    cx: &'cx mut TestAppContext,
    html: &str,
    own: bool,
) -> (&'cx mut VisualTestContext, Arc<Mutex<Vec<SharedString>>>) {
    cx.update(gpui_base::init);
    let clicked = Arc::default();
    let view = Html {
        source: html.to_owned().into(),
        clicked: Arc::clone(&clicked),
        own,
    };
    let (_, cx) = cx.add_window_view(move |_, _| view);
    cx.run_until_parked();
    (cx, clicked)
}

/// The pills the window last painted, in scaled pixels: each box of the
/// pill background with its largest corner radius. GPUI splits a rounded
/// quad into pieces that share its bounds, so each box counts once.
fn pills(cx: &mut VisualTestContext) -> Vec<(Bounds<ScaledPixels>, ScaledPixels)> {
    pills_of(cx, pill())
}

/// The pills the window last painted in `background`, as [`pills`] counts
/// them.
fn pills_of(cx: &mut VisualTestContext, background: Hsla) -> Vec<(Bounds<ScaledPixels>, ScaledPixels)> {
    cx.update(|window, _| {
        let mut pills: Vec<(Bounds<ScaledPixels>, ScaledPixels)> = Vec::new();
        for quad in window.painted_quads() {
            if quad.background != Background::from(background) {
                continue;
            }
            let radii = quad.corner_radii;
            let largest = [radii.top_right, radii.bottom_left, radii.bottom_right]
                .into_iter()
                .fold(radii.top_left, ScaledPixels::max);
            match pills.iter_mut().find(|(bounds, _)| *bounds == quad.bounds) {
                Some((_, radius)) => *radius = (*radius).max(largest),
                None => pills.push((quad.bounds, largest)),
            }
        }
        pills
    })
}

#[test]
fn a_mention_paints_a_rounded_pill_behind_its_words() {
    let mut cx = real_text();
    let (cx, _) = open(&mut cx, "<p>hi <span data-mention>@Mika</span> there</p>");

    let pills = pills(cx);
    let glyphs: Vec<_> = cx
        .update(|window, _| window.painted_sprites())
        .into_iter()
        .filter(|sprite| sprite.color == pill_ink())
        .collect();

    assert_eq!(pills.len(), 1, "{pills:?}");
    let (bounds, radius) = pills[0];
    assert!(radius > ScaledPixels(0.0), "the pill is rounded");
    assert_eq!(glyphs.len(), "@Mika".len());
    assert!(glyphs.iter().all(|glyph| bounds.contains(&glyph.bounds.center())));
}

#[test]
fn the_words_around_a_mention_keep_their_ink() {
    let mut cx = real_text();
    let (cx, _) = open(&mut cx, "<p>hi <span data-mention>@Mika</span> there</p>");

    let around = cx
        .update(|window, _| window.painted_sprites())
        .into_iter()
        .filter(|sprite| sprite.color == ink())
        .count();

    assert_eq!(around, "hithere".len());
}

#[test]
fn a_linked_mention_paints_no_underline_and_keeps_its_ink() {
    let mut cx = real_text();
    let (cx, _) = open(
        &mut cx,
        r##"<p>hi <a href="#mention-0"><span data-mention>@Mika</span></a></p>"##,
    );

    let underlines = cx.update(|window, _| window.painted_underlines());
    let inked = cx
        .update(|window, _| window.painted_sprites())
        .into_iter()
        .filter(|sprite| sprite.color == pill_ink())
        .count();

    assert_eq!(underlines.len(), 0, "{underlines:?}");
    assert_eq!(inked, "@Mika".len());
}

#[test]
fn a_click_on_a_linked_mention_reports_its_link() {
    let mut cx = real_text();
    let (cx, clicked) = open(
        &mut cx,
        r##"<p>hi <a href="#mention-0"><span data-mention>@Mika</span></a></p>"##,
    );
    let (bounds, _) = pills(cx)[0];
    let scale = cx.update(|window, _| window.scale_factor());
    let centre = bounds.center();

    cx.simulate_click(
        gpui::point(px(centre.x.0 / scale), px(centre.y.0 / scale)),
        Modifiers::none(),
    );

    assert_eq!(*clicked.lock().unwrap(), [SharedString::from("#mention-0")]);
}

#[test]
fn a_mention_inside_a_spoiler_stays_covered() {
    let mut cx = real_text();
    let (cx, _) = open(
        &mut cx,
        "<p>hi <span data-mx-spoiler>it was <span data-mention>@Mika</span></span></p>",
    );

    let inked = cx
        .update(|window, _| window.painted_sprites())
        .into_iter()
        .filter(|sprite| sprite.color.a > 0.0)
        .count();

    assert_eq!(pills(cx), []);
    assert_eq!(inked, "hi".len());
}

/// How many glyphs the window last painted in `color`.
fn inked(cx: &mut VisualTestContext, color: Hsla) -> usize {
    cx.update(|window, _| window.painted_sprites())
        .into_iter()
        .filter(|sprite| sprite.color == color)
        .count()
}

#[test]
fn a_mention_of_you_paints_its_own_pill_beside_another_mention() {
    let mut cx = real_text();
    let (cx, _) = open(
        &mut cx,
        r#"<p><span data-mention="you">@Me</span> and <span data-mention>@Mika</span></p>"#,
    );

    assert_eq!(pills_of(cx, own_pill()).len(), 1);
    assert_eq!(pills(cx).len(), 1);
    assert_eq!(inked(cx, own_ink()), "@Me".len());
    assert_eq!(inked(cx, pill_ink()), "@Mika".len());
}

#[test]
fn without_a_style_of_its_own_a_mention_of_you_paints_as_any_pill() {
    let mut cx = real_text();
    let (cx, _) = open_styled(&mut cx, r#"<p><span data-mention="you">@Me</span></p>"#, false);

    assert_eq!(pills(cx).len(), 1);
    assert_eq!(inked(cx, pill_ink()), "@Me".len());
}

#[test]
fn a_mention_of_you_inside_a_spoiler_stays_covered() {
    let mut cx = real_text();
    let (cx, _) = open(
        &mut cx,
        r#"<p>hi <span data-mx-spoiler>it was <span data-mention="you">@Me</span></span></p>"#,
    );

    assert_eq!(pills_of(cx, own_pill()), []);
    assert_eq!(inked(cx, own_ink()), 0);
}
