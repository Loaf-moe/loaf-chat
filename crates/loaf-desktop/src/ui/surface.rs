//! The surface every screen sits on.

use gpui::{AnyElement, App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div};
use gpui_base::TextSelectionLayer;

use crate::ui::fonts;
use crate::ui::theme::Scheme;

/// Fills the window with the surface colour and sets the text colour and
/// body face for what it holds. Selectable text it holds can be selected.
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
        let theme = *cx.global::<Scheme>();
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.ink)
            .font_family(fonts::BODY)
            .child(TextSelectionLayer)
            .child(self.content)
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{
        Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton, Render, TestAppContext, Window,
        WindowAppearance, div, point, px,
    };
    use gpui_base::TextSelection;

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::selectable_text::SelectableText;
    use crate::ui::text::TextStyle;

    /// A surface holding one line that can be selected.
    struct Page;

    impl Render for Page {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            Surface::new(
                div()
                    .debug_selector(|| "line".into())
                    .w(px(400.0))
                    .child(SelectableText::new("line", TextStyle::Body, "fresh from the oven")),
            )
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn text_on_a_surface_can_be_selected(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Page);
        cx.run_until_parked();
        let line = cx.debug_bounds("line").unwrap();
        let from = point(line.left() + px(1.0), line.center().y);
        let to = point(line.right(), line.center().y);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| assert_eq!(TextSelection::selected_text(window, cx), "fresh from the oven"));
    }
}
