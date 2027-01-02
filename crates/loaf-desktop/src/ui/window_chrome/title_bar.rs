//! Loaf's title bar, on the systems where Loaf draws the window buttons:
//! Linux and Windows. It is gpui-component's title bar, unpainted.

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, px,
};

use super::{HEIGHT, SELECTOR, trailing_control};
use crate::ui::theme::{SPACE_2, Scheme};

/// How tall the line between Loaf's controls and the window buttons is.
const DIVIDER_HEIGHT: f32 = 20.0;

/// Whether the desktop puts window buttons at the title bar's right end.
#[cfg(target_os = "linux")]
fn has_buttons_at_the_end(cx: &App) -> bool {
    cx.button_layout()
        .unwrap_or_else(gpui::WindowButtonLayout::linux_default)
        .right
        .iter()
        .any(Option::is_some)
}

/// Whether window buttons are at the title bar's right end: on Windows
/// they always are.
#[cfg(target_os = "windows")]
const fn has_buttons_at_the_end(_cx: &App) -> bool {
    true
}

/// `control` at the end of the title bar's own row: before a line and the
/// window buttons where they are at that end, else `space-2` in from the
/// window's edge.
fn trailing_in_bar(control: AnyElement, cx: &App) -> impl IntoElement {
    let scheme = *cx.global::<Scheme>();
    let row = div()
        .size_full()
        .flex()
        .items_center()
        .justify_end()
        .child(trailing_control(control));
    if has_buttons_at_the_end(cx) {
        row.child(
            div()
                .flex_none()
                .w(px(1.0))
                .h(px(DIVIDER_HEIGHT))
                .mx(SPACE_2)
                .bg(scheme.border),
        )
    } else {
        row.pr(SPACE_2)
    }
}

/// The title bar across the top of the window: it moves, maximises and
/// closes the window, and is unpainted and borderless.
#[derive(IntoElement)]
pub(super) struct TitleBar {
    /// The control at its end, before the window buttons.
    trailing: Option<AnyElement>,
}

impl TitleBar {
    /// A title bar with `trailing` at its end.
    pub(super) const fn new(trailing: Option<AnyElement>) -> Self {
        Self { trailing }
    }
}

impl RenderOnce for TitleBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let trailing = self.trailing.map(|control| trailing_in_bar(control, cx));
        div()
            .debug_selector(|| SELECTOR.to_owned())
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            // A column stretches the title bar across the window.
            .flex()
            .flex_col()
            .child(
                gpui_component::TitleBar::new()
                    .h(px(HEIGHT))
                    .bg(gpui::transparent_black())
                    .border_0()
                    .children(trailing),
            )
    }
}
