//! The surface every screen sits on.

use gpui::{AnyElement, App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div};
use gpui_base::TextSelectionLayer;

use crate::ui::fonts;
use crate::ui::theme::Scheme;

/// Fills the window with the surface colour and sets the text colour and
/// body face for what it holds. Emoji it holds, in any family, are drawn by
/// the emoji family. Selectable text it holds can be selected.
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
        let mut surface = div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.ink)
            .font_family(fonts::BODY);
        surface.text_style().font_fallbacks = Some(fonts::emoji_fallbacks());
        surface.child(TextSelectionLayer).child(self.content)
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::RefCell;

    use gpui::{
        Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton, Render, TestAppContext, Window,
        WindowAppearance, canvas, div, point, px,
    };
    use gpui_base::TextSelection;

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::selectable_text::SelectableText;
    use crate::ui::text::TextStyle;

    /// A surface holding one line that can be selected.
    struct Page {
        /// What the line says.
        line: &'static str,
        /// The fallback families of text set in the display family on the
        /// surface, once it has been drawn.
        display_fallbacks: Rc<RefCell<Vec<String>>>,
    }

    impl Page {
        /// A page whose line says `line`.
        fn new(line: &'static str) -> Self {
            Self {
                line,
                display_fallbacks: Rc::default(),
            }
        }
    }

    impl Render for Page {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let display_fallbacks = Rc::clone(&self.display_fallbacks);
            Surface::new(
                div()
                    .debug_selector(|| "line".into())
                    .w(px(400.0))
                    .child(SelectableText::new("line", TextStyle::Body, self.line))
                    .child(div().font_family(fonts::DISPLAY).child(canvas(
                        move |_, window, _| {
                            let fallbacks = window.text_style().font_fallbacks;
                            *display_fallbacks.borrow_mut() =
                                fallbacks.map_or_else(Vec::new, |fallbacks| fallbacks.fallback_list().to_vec());
                        },
                        |_, (), _, _| {},
                    ))),
            )
        }
    }

    /// Drags the pointer from the line's left edge to `reach` pixels in.
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn select_from_the_left(cx: &mut gpui::VisualTestContext, reach: gpui::Pixels) {
        let line = cx.debug_bounds("line").unwrap();
        let from = point(line.left() + px(1.0), line.top() + px(4.0));
        let to = point(line.left() + reach, line.top() + px(4.0));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn another_family_on_a_surface_falls_back_to_the_emoji_family(cx: &mut TestAppContext) {
        let (page, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Page::new("fresh from the oven"));
        cx.run_until_parked();
        let fallbacks = cx.read(|cx| page.read(cx).display_fallbacks.borrow().clone());
        assert_eq!(fallbacks, [fonts::EMOJI]);
    }

    #[gpui::test]
    fn a_line_of_emoji_sequences_is_copied_as_its_unicode(cx: &mut TestAppContext) {
        let line = "tea \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} \u{1f44d}\u{1f3fd} \u{1f1ef}\u{1f1f5}";
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Page::new(line));
        cx.run_until_parked();
        select_from_the_left(cx, px(400.0));
        cx.update(|window, cx| assert_eq!(TextSelection::selected_text(window, cx), line));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn text_on_a_surface_can_be_selected(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Page::new("fresh from the oven"));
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
