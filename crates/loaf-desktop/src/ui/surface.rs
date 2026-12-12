//! The surface every screen sits on.

use gpui::{AnyElement, App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div};

use crate::ui::fonts;
use crate::ui::theme::Theme;

/// Fills the window with the surface colour and sets the text colour and
/// body face for what it holds.
#[derive(IntoElement)]
pub struct Surface {
    /// What it holds; it lays itself out.
    content: AnyElement,
}

impl Surface {
    /// A surface holding `content`.
    pub fn new(content: impl IntoElement) -> Self {
        Self {
            content: content.into_any_element(),
        }
    }
}

impl RenderOnce for Surface {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(fonts::BODY)
            .child(self.content)
    }
}
