//! The red-washed note an error sits in.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    px,
};

use crate::ui::theme::Theme;

/// One error, in words.
#[derive(IntoElement)]
pub struct ErrorNote {
    /// The words.
    text: SharedString,
}

impl ErrorNote {
    /// A note saying `text`.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }
}

impl RenderOnce for ErrorNote {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        // Tests find any note by "error" and its words by "error: …".
        div().w_full().debug_selector(|| "error".to_owned()).child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(theme.radius_note)
                .bg(theme.accent_wash)
                .text_color(theme.accent_deep)
                .text_sm()
                .debug_selector(|| format!("error: {}", self.text))
                .child(self.text),
        )
    }
}
