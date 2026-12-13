//! The inset panel the channel column and the content sit on, and the
//! hairlines that divide it.

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div,
};

use crate::ui::theme::{LINE_HAIRLINE, RADIUS_XL, Scheme};

/// A `surface` panel with a hairline top and leading edge in `border` and a
/// `radius-xl` top-leading corner, filling the space it is given.
#[derive(IntoElement)]
pub struct InsetPanel {
    /// What sits on it.
    content: AnyElement,
}

impl InsetPanel {
    /// The panel holding `content`.
    pub fn new(content: impl IntoElement) -> Self {
        Self {
            content: content.into_any_element(),
        }
    }
}

impl RenderOnce for InsetPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        div()
            .debug_selector(|| "inset-panel".to_owned())
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(scheme.surface)
            .border_t(LINE_HAIRLINE)
            .border_l(LINE_HAIRLINE)
            .border_color(scheme.border)
            .rounded_tl(RADIUS_XL)
            .child(self.content)
    }
}

/// A hairline in `border`.
#[derive(IntoElement, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Divider {
    /// Across the full width.
    Across,
    /// Down the full height.
    Down,
}

impl RenderOnce for Divider {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let line = div().flex_none().bg(scheme.border);
        match self {
            Self::Across => line
                .debug_selector(|| "divider across".to_owned())
                .w_full()
                .h(LINE_HAIRLINE),
            Self::Down => line
                .debug_selector(|| "divider down".to_owned())
                .h_full()
                .w(LINE_HAIRLINE),
        }
    }
}
