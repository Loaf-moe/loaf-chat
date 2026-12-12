//! A Matrix user id as a title.

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::ui::fonts;
use crate::ui::theme::Scheme;

/// "@alice*:loaf.moe*": the id in the display face, its server in the accent.
#[derive(IntoElement)]
pub struct UserIdTitle {
    /// The id up to its server: `@alice`.
    local: SharedString,
    /// The rest: `:loaf.moe`.
    server: SharedString,
}

impl UserIdTitle {
    /// The title for `local` followed by `server`.
    pub fn new(local: impl Into<SharedString>, server: impl Into<SharedString>) -> Self {
        Self {
            local: local.into(),
            server: server.into(),
        }
    }
}

impl RenderOnce for UserIdTitle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        div()
            .flex()
            .font_family(fonts::DISPLAY)
            .text_size(px(30.0))
            .child(self.local)
            .child(div().text_color(theme.accent).child(self.server))
    }
}
