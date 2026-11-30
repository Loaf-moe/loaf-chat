//! The working spinner, in the accent red.

use gpui::{App, IntoElement, RenderOnce, Window};
use gpui_component::spinner::Spinner as Ring;

use crate::ui::theme::Theme;

/// A spinning ring.
#[derive(IntoElement, Default)]
pub struct Spinner;

impl RenderOnce for Spinner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        Ring::new().color(cx.global::<Theme>().accent)
    }
}
