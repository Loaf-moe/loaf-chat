//! What the crate's unit tests share: a themed test window.
#![cfg(test)]

use gpui::TestAppContext;

use crate::ui::fonts;
use crate::ui::theme::Theme;

/// Opens a test window on the root `build` makes, with the theme for
/// `appearance`, the fonts and gpui-component ready.
pub fn themed_window<V>(
    cx: &mut TestAppContext,
    appearance: gpui::WindowAppearance,
    build: impl FnOnce(&mut gpui::Window, &mut gpui::Context<V>) -> V,
) -> (gpui::Entity<V>, &mut gpui::VisualTestContext)
where
    V: gpui::Render,
{
    cx.update(|cx| {
        gpui_component::init(cx);
        fonts::register(cx).unwrap();
        cx.set_global(Theme::for_appearance(appearance));
    });
    cx.add_window_view(build)
}
