//! Text that can be selected and copied, set in a type style.

use gpui::{App, ElementId, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div};
use gpui_base::SelectableText as Selectable;

use crate::ui::text::{TextStyle, Tone};
use crate::ui::theme::Scheme;

/// Words in a type style and tone that can be selected with the pointer and
/// copied, such as an error people quote when asking for help. It goes
/// anywhere [`Text`](crate::ui::text::Text) goes.
#[derive(IntoElement)]
pub struct SelectableText {
    /// Names this run in the window's selection.
    id: ElementId,
    /// How it's set.
    style: TextStyle,
    /// Its colour.
    tone: Tone,
    /// What it says.
    words: SharedString,
}

impl SelectableText {
    /// `text` in `style`, in ink, selectable as `id`.
    pub fn new(id: impl Into<ElementId>, style: TextStyle, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            style,
            tone: Tone::Ink,
            words: text.into(),
        }
    }

    /// Sets its colour.
    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for SelectableText {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let text = self.style.cased(self.words);
        self.style
            .apply(div())
            .text_color(self.tone.color(&scheme))
            .child(Selectable::new(self.id, text).selection_color(scheme.selection))
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{
        Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton, Render, TestAppContext,
        VisualTestContext, Window, WindowAppearance, div, point, px,
    };
    use gpui_base::{TextSelection, TextSelectionLayer};

    use super::*;
    use crate::test_support::themed_window;

    /// An error to select, alone in a window.
    struct Error;

    impl Render for Error {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(TextSelectionLayer).child(
                div()
                    .w(px(400.0))
                    .debug_selector(|| "error".into())
                    .child(SelectableText::new("error", TextStyle::Body, "Can't reach loaf.moe.").tone(Tone::Danger)),
            )
        }
    }

    /// Drags the pointer across `from` to `to` with the button held.
    fn drag(cx: &mut VisualTestContext, from: gpui::Point<gpui::Pixels>, to: gpui::Point<gpui::Pixels>) {
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn dragging_across_selects_the_words(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Error);
        cx.run_until_parked();
        let bounds = cx.debug_bounds("error").unwrap();
        drag(
            cx,
            point(bounds.left() + px(1.0), bounds.center().y),
            point(bounds.right(), bounds.center().y),
        );
        cx.run_until_parked();
        cx.update(|window, cx| assert_eq!(TextSelection::selected_text(window, cx), "Can't reach loaf.moe."));
    }

    #[gpui::test]
    fn it_is_set_in_its_type_style(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Error);
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("error").unwrap().size.height,
            TextStyle::Body.face().line_height
        );
    }
}
