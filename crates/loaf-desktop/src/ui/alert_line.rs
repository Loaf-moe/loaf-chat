//! A line that says what went wrong: an alert icon, then the sentence in
//! `danger`, which can be selected.

use gpui::{Div, ElementId, ParentElement as _, Pixels, SharedString, Styled as _, div, px};
use gpui_component::{Icon, IconName};

use crate::ui::selectable_text::SelectableText;
use crate::ui::text::{TextStyle, Tone};
use crate::ui::theme::{ICON_SM, Scheme};

/// How far the icon sits below the line's top, which centres its 16px on
/// the sentence's first 18px line.
const ICON_DROP: Pixels = px(1.0);

/// The alert icon, `gap` before `sentence`, which wraps beside it; `key`
/// names the sentence's selection.
pub fn alert_line(key: impl Into<ElementId>, sentence: SharedString, gap: Pixels, scheme: &Scheme) -> Div {
    div()
        .flex()
        .items_start()
        .gap(gap)
        .child(
            div()
                .flex_none()
                .mt(ICON_DROP)
                .child(Icon::new(IconName::CircleAlert).size(ICON_SM).text_color(scheme.danger)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(SelectableText::new(key, TextStyle::BodySm, sentence).tone(Tone::Danger)),
        )
}
