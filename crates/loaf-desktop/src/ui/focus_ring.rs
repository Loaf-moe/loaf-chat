//! The focus ring: a `line-focus` ring in `focus`, `line-focus` out from the
//! control's edge, shown when focus came from the keyboard.

use gpui::{BoxShadow, Pixels, point, px};

use crate::ui::theme::{LINE_FOCUS, Scheme};

/// How far the ring's outer edge reaches past the control: its `line-focus`
/// offset plus its `line-focus` width.
const RING_REACH: Pixels = px(4.0);

/// The ring as shadows under a control: the `focus` ring, then the gap in the
/// page's `bg` over it. Add the control's own shadows after these.
#[must_use]
pub fn focus_ring(scheme: &Scheme) -> Vec<BoxShadow> {
    let ring = |color, spread| BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: spread,
        inset: false,
    };
    vec![ring(scheme.focus, RING_REACH), ring(scheme.bg, LINE_FOCUS)]
}
