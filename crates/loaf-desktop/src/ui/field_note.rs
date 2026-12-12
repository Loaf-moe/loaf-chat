//! The small muted line under a field.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    px,
};

use crate::ui::theme::Scheme;

/// One small muted line that keeps its height when empty, so the form
/// under it stays put. Tests find it as `<name> <text>`.
#[derive(IntoElement)]
pub struct FieldNote {
    /// What the note is about, for its debug label: `lookup`.
    name: &'static str,
    /// The words; empty shows nothing.
    text: SharedString,
}

impl FieldNote {
    /// A note called `name` saying `text`.
    pub fn new(name: &'static str, text: impl Into<SharedString>) -> Self {
        Self {
            name,
            text: text.into(),
        }
    }
}

impl RenderOnce for FieldNote {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        let label = format!("{} {}", self.name, self.text);
        div()
            .h(px(18.0))
            .px(px(4.0))
            .text_xs()
            .text_color(theme.ink_muted)
            .debug_selector(move || label)
            .child(self.text)
    }
}
