//! The navy panel beside the sign-in form.

use gpui::{
    App, BoxShadow, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, point, px, relative,
};

use crate::ui::fonts;
use crate::ui::theme::{RADIUS_XL, Scheme};

/// The brand panel: the "l." tile, "your crew is *waiting*", and the line under it.
#[derive(IntoElement, Default)]
pub struct BrandPanel;

impl RenderOnce for BrandPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        // A soft red glow at the bottom left: a small circle with a wide blur.
        let glow = div()
            .absolute()
            .left(px(40.0))
            .bottom(px(30.0))
            .size(px(40.0))
            .rounded_full()
            .shadow(vec![BoxShadow {
                color: theme.shadow_accent.color,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(180.0),
                spread_radius: px(90.0),
                inset: false,
            }]);
        let tile = div()
            .size(px(44.0))
            .rounded(RADIUS_XL)
            .bg(theme.on_ink)
            .flex()
            .items_center()
            .justify_center()
            .font_family(fonts::DISPLAY)
            .text_size(px(28.0))
            .text_color(theme.surface_ink)
            .child("l")
            .child(div().text_color(theme.accent).child("."));
        div()
            .relative()
            .overflow_hidden()
            .h_full()
            .w(relative(0.38))
            .flex_none()
            .bg(theme.surface_ink)
            .text_color(theme.on_ink)
            .flex()
            .flex_col()
            .justify_end()
            .p(px(32.0))
            .child(glow)
            .child(tile)
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .gap(px(7.0))
                    .font_family(fonts::DISPLAY)
                    .text_size(px(28.0))
                    .child("your crew is")
                    .child(div().text_color(theme.accent_soft).italic().child("waiting")),
            )
            .child(
                div()
                    .mt(px(6.0))
                    .text_sm()
                    .opacity(0.7)
                    .child("chat for friends & family 🍞"),
            )
    }
}
