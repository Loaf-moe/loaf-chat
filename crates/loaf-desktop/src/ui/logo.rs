//! The loaf logo: the cat loaf and its dot, and the wordmark beside it.
//! Every measurement is set in ems of the wordmark's size.
#![expect(
    clippy::float_arithmetic,
    reason = "the logo's geometry is set in fractions of its size"
)]

use gpui::{
    App, Bounds, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    SharedString, Size, Styled as _, TransformationMatrix, Window, div, fill, point, prelude::FluentBuilder as _, px,
    size, svg,
};

use crate::messages;
use crate::ui::fonts;
use crate::ui::theme::{RADIUS_FULL, Scheme};

/// The mark's width, in ems.
const MARK_WIDTH: f32 = 0.958;
/// The mark's height, in ems: its ear tips meet the top of the `l`.
const MARK_HEIGHT: f32 = 0.755;
/// Both dots' side, in ems.
const DOT: f32 = 0.17;
/// The space either side of the wordmark's dot, in ems.
const DOT_MARGIN: f32 = 0.04;
/// The gap between the mark and the wordmark, in ems.
const GAP: f32 = 0.32;
/// How far Lora's baseline sits above the bottom of a line one em tall, in
/// ems: its 1.006 ascent and 0.274 descent centred in the line.
const BASELINE_LIFT: f32 = 0.134;
/// The app icon's corner, as a fraction of its side.
const TILE_RADIUS: f32 = 0.28;
/// The mark's width on the app icon, as a fraction of its side.
const TILE_MARK: f32 = 0.66;
/// The second word's opacity on an ink panel.
const ON_INK_QUIET: f32 = 0.72;

/// Which parts of the logo show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variant {
    /// The mark and the wordmark.
    Lockup,
    /// The cat and its dot.
    Mark,
    /// The words alone.
    Wordmark,
    /// The mark centred on a rounded tile.
    AppIcon,
}

/// The ground the logo sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ground {
    /// The page: `ink` with `accent` dots.
    Page,
    /// An ink panel: `on-ink`, with `logo-dot-on-ink` for the dots.
    Ink,
    /// One colour throughout, for where the accent isn't available.
    SingleInk,
}

/// The colours one rendering uses.
struct Colors {
    /// The cat and `loaf`.
    ink: Hsla,
    /// Both dots.
    dot: Hsla,
    /// The second word.
    quiet: Hsla,
    /// The second word's opacity.
    quiet_opacity: f32,
}

impl Ground {
    /// Its colours in `scheme`.
    const fn colors(self, scheme: &Scheme) -> Colors {
        match self {
            Self::Page => Colors {
                ink: scheme.ink,
                dot: scheme.accent,
                quiet: scheme.ink_muted,
                quiet_opacity: 1.0,
            },
            Self::Ink => Colors {
                ink: scheme.on_ink,
                dot: scheme.logo_dot_on_ink,
                quiet: scheme.on_ink,
                quiet_opacity: ON_INK_QUIET,
            },
            Self::SingleInk => Colors {
                ink: scheme.ink,
                dot: scheme.ink,
                quiet: scheme.ink,
                quiet_opacity: 1.0,
            },
        }
    }
}

/// The loaf logo for one product.
#[derive(IntoElement)]
pub struct Logo {
    /// Which parts show.
    variant: Variant,
    /// The wordmark's second word: `chat` for loaf.chat.
    product: SharedString,
    /// The wordmark's font size; the app icon's side.
    size: Pixels,
    /// What it sits on.
    ground: Ground,
}

impl Logo {
    /// A logo of `variant` for `product`.
    fn new(variant: Variant, product: SharedString) -> Self {
        Self {
            variant,
            product,
            size: px(32.0),
            ground: Ground::Page,
        }
    }

    /// The mark and the wordmark `loaf.{product}`.
    pub fn lockup(product: impl Into<SharedString>) -> Self {
        Self::new(Variant::Lockup, product.into())
    }

    /// The cat and its dot.
    #[must_use]
    pub fn mark() -> Self {
        Self::new(Variant::Mark, SharedString::default())
    }

    /// The wordmark `loaf.{product}` alone.
    pub fn wordmark(product: impl Into<SharedString>) -> Self {
        Self::new(Variant::Wordmark, product.into())
    }

    /// The mark on its rounded tile.
    #[must_use]
    pub fn app_icon() -> Self {
        Self::new(Variant::AppIcon, SharedString::default())
    }

    /// Sets the wordmark's font size, or the app icon's side.
    #[must_use]
    pub const fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// Colours it for an ink panel.
    #[must_use]
    pub const fn on_ink(mut self) -> Self {
        self.ground = Ground::Ink;
        self
    }

    /// Draws it all in `ink`.
    #[must_use]
    pub const fn single_ink(mut self) -> Self {
        self.ground = Ground::SingleInk;
        self
    }
}

/// The cat's drawing.
const CAT: &str = "logo/cat.svg";

/// The mark's size when it is `width` wide.
pub(crate) fn mark_size(width: Pixels) -> Size<Pixels> {
    size(width, px(f32::from(width) * MARK_HEIGHT / MARK_WIDTH))
}

/// Paints the mark over `bounds`: the cat in `ink`, and `dot` at its
/// bottom right. For a mark drawn in parts, such as the loading loaf's.
pub(crate) fn paint_mark(bounds: Bounds<Pixels>, ink: Hsla, dot: Hsla, window: &mut Window, cx: &App) {
    if let Err(error) = window.paint_svg(bounds, CAT.into(), None, TransformationMatrix::unit(), ink, cx) {
        tracing::warn!(%error, "couldn't paint the loaf mark");
    }
    let side = f32::from(bounds.size.width) * DOT / MARK_WIDTH;
    let corner = bounds.bottom_right();
    let spot = Bounds::new(
        point(px(f32::from(corner.x) - side), px(f32::from(corner.y) - side)),
        size(px(side), px(side)),
    );
    window.paint_quad(fill(spot, dot).corner_radii(px(side / 2.0)));
}

/// The cat `width` wide with its dot at its bottom right.
fn cat(width: f32, ink: Hsla, dot: Hsla) -> Div {
    let side = width * DOT / MARK_WIDTH;
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(width * MARK_HEIGHT / MARK_WIDTH))
        .child(svg().path(CAT).absolute().size_full().text_color(ink))
        .child(
            div()
                .debug_selector(|| "logo mark dot".into())
                .absolute()
                .right_0()
                .bottom_0()
                .size(px(side))
                .rounded(RADIUS_FULL)
                .bg(dot),
        )
}

/// `loaf.{product}` at `em`, each part's line one em tall.
fn words(em: f32, product: SharedString, colors: &Colors) -> Div {
    div()
        .flex()
        .items_end()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.ink)
                .child(messages::LOAF),
        )
        .child(
            div()
                .debug_selector(|| "logo word dot".into())
                .flex_none()
                .mx(px(em * DOT_MARGIN))
                .mb(px(em * BASELINE_LIFT))
                .size(px(em * DOT))
                .rounded(RADIUS_FULL)
                .bg(colors.dot),
        )
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.quiet)
                .opacity(colors.quiet_opacity)
                .child(product),
        )
}

impl RenderOnce for Logo {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let em = f32::from(self.size);
        if self.variant == Variant::AppIcon {
            return div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(self.size)
                .rounded(px(em * TILE_RADIUS))
                .bg(scheme.logo_tile)
                .child(cat(em * TILE_MARK, scheme.logo_glyph, scheme.logo_dot));
        }
        let colors = self.ground.colors(&scheme);
        let lift = px(em * BASELINE_LIFT);
        div()
            .flex()
            .flex_none()
            .items_end()
            .font_family(fonts::DISPLAY)
            .text_size(self.size)
            .line_height(self.size)
            .when(self.variant != Variant::Wordmark, |logo| {
                let gap = if self.variant == Variant::Lockup {
                    px(em * GAP)
                } else {
                    px(0.0)
                };
                logo.child(cat(em * MARK_WIDTH, colors.ink, colors.dot).mb(lift).mr(gap))
            })
            .when(self.variant != Variant::Mark, |logo| {
                logo.child(words(em, self.product, &colors))
            })
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, WindowAppearance, div, px};

    use super::*;
    use crate::test_support::themed_window;

    /// The chat lockup at 28px.
    struct Lockup;

    impl Render for Lockup {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().child(Logo::lockup("chat").size(px(28.0)))
        }
    }

    #[gpui::test]
    fn both_dots_match_and_share_a_baseline(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Lockup);
        cx.run_until_parked();
        let mark = cx.debug_bounds("logo mark dot").unwrap();
        let word = cx.debug_bounds("logo word dot").unwrap();
        assert_eq!(mark.size, word.size);
        assert!(
            (f32::from(mark.size.width) - 0.17 * 28.0).abs() <= 0.5,
            "layout snaps to whole pixels: {:?}",
            mark.size
        );
        assert_eq!(mark.bottom(), word.bottom());
    }
}
