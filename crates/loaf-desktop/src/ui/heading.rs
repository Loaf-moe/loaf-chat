//! A Lora heading whose last word is the italic red flourish.

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::ui::fonts;
use crate::ui::theme::Scheme;

/// "lead *accent*".
#[derive(IntoElement)]
pub struct Heading {
    /// The plain words.
    lead: SharedString,
    /// The italic red word.
    accent: SharedString,
}

impl Heading {
    /// "lead *accent*".
    pub fn new(lead: impl Into<SharedString>, accent: impl Into<SharedString>) -> Self {
        Self {
            lead: lead.into(),
            accent: accent.into(),
        }
    }
}

impl RenderOnce for Heading {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        div()
            .flex()
            .gap(px(7.0))
            .font_family(fonts::DISPLAY)
            .text_size(px(26.0))
            .text_color(theme.ink)
            .child(self.lead)
            .child(div().text_color(theme.accent).italic().child(self.accent))
    }
}
