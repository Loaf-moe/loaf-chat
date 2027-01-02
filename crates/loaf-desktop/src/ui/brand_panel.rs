//! The ink panel beside the sign-in form: the lockup, "your crew is
//! *waiting*", and the line under it.

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, px, relative};

use crate::messages;
use crate::ui::heading::Heading;
use crate::ui::logo::Logo;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_4, SPACE_8, Scheme};

/// The line under the heading's opacity on the panel.
const LINE_OPACITY: f32 = 0.8;

/// The brand panel, 38% of the window's width.
#[derive(IntoElement, Default)]
pub struct BrandPanel;

impl RenderOnce for BrandPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        div()
            .h_full()
            .w(relative(0.38))
            .flex_none()
            .overflow_hidden()
            .bg(scheme.surface_ink)
            .flex()
            .flex_col()
            .justify_end()
            .gap(SPACE_4)
            .p(SPACE_8)
            .child(Logo::lockup(messages::CHAT).size(px(28.0)).on_ink())
            .child(
                Heading::new(TextStyle::DisplayMd, messages::YOUR_CREW_IS)
                    .emphasis(messages::WAITING)
                    .on_ink(),
            )
            .child(
                div()
                    .opacity(LINE_OPACITY)
                    .child(Text::new(TextStyle::Body, messages::CHAT_FOR_FRIENDS_AND_FAMILY).tone(Tone::OnInk)),
            )
    }
}
