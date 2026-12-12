//! The muted line under a heading.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    px,
};

use crate::ui::theme::Scheme;

/// One muted line, with the space that sets it off from what follows.
/// Tests find it as `subtitle <text>`.
#[derive(IntoElement)]
pub struct Subtitle {
    /// The words.
    text: SharedString,
}

impl Subtitle {
    /// A subtitle saying `text`.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }
}

impl RenderOnce for Subtitle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        let label = format!("subtitle {}", self.text);
        div()
            .pb(px(8.0))
            .text_sm()
            .text_color(theme.ink_muted)
            .debug_selector(move || label)
            .child(self.text)
    }
}
