//! The small mono label above a title.

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div};

use crate::ui::fonts;
use crate::ui::theme::Scheme;

/// A few muted words in the mono face: "SIGNED IN".
#[derive(IntoElement)]
pub struct Eyebrow {
    /// The words.
    text: SharedString,
}

impl Eyebrow {
    /// An eyebrow saying `text`.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }
}

impl RenderOnce for Eyebrow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        div()
            .font_family(fonts::MONO)
            .text_xs()
            .text_color(theme.ink_muted)
            .child(self.text)
    }
}
