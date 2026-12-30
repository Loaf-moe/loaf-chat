//! The words that appear beside a control while the pointer rests on it.

use gpui::{AnyView, App, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, Window, div};
use gpui_component::tooltip::Tooltip;

use crate::ui::fonts;

/// Builds the tooltip saying `words`. GPUI draws a tooltip outside the
/// screen's [`Surface`](crate::ui::surface::Surface), so it names the emoji
/// family as its own fallback.
pub fn build_tooltip(words: SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    let mut tooltip = Tooltip::element(move |_, _| {
        let label = words.clone();
        div()
            .debug_selector(move || format!("tooltip {label}"))
            .child(words.clone())
    });
    tooltip.text_style().font_fallbacks = Some(fonts::emoji_fallbacks());
    tooltip.build(window, cx)
}
