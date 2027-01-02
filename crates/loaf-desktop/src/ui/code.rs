//! The design system's Code, in its inline form: a command, file name or
//! address inside a sentence, set in IBM Plex Mono on a sunken ground.

use gpui::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
    Window, div, px,
};
use gpui_base::SelectableText as Selectable;

use crate::ui::fonts;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_SM, Scheme};

/// "0.875 of the surrounding text size", beside `body` text at 15px.
const SIZE: f32 = 13.125;
/// The snippet's own line, inside a sentence's 22px one.
const LINE_HEIGHT: f32 = 16.0;
/// "1px above and below".
const PAD_Y: f32 = 1.0;
/// "5px each side".
const PAD_X: f32 = 5.0;
/// The room a space takes between two words of `body` text.
const WORD_GAP: f32 = 4.0;

/// A snippet of code inside a sentence of `body` text, which can be selected
/// and copied. It stays in one piece.
#[derive(IntoElement)]
pub struct InlineCode {
    /// What it says, which also names it in the window's selection.
    code: SharedString,
}

impl InlineCode {
    /// The snippet `code`.
    pub fn new(code: impl Into<SharedString>) -> Self {
        Self { code: code.into() }
    }
}

impl RenderOnce for InlineCode {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let name = self.code.clone();
        div()
            .debug_selector(move || format!("code {name}"))
            .flex_none()
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .rounded(RADIUS_SM)
            .bg(scheme.surface_sunken)
            .border(LINE_HAIRLINE)
            .border_color(scheme.border)
            .font_family(fonts::MONO)
            .font_weight(FontWeight::NORMAL)
            .text_size(px(SIZE))
            .line_height(px(LINE_HEIGHT))
            .text_color(scheme.ink)
            .child(
                Selectable::new(SharedString::from(format!("code {}", self.code)), self.code)
                    .selection_color(scheme.selection),
            )
    }
}

/// A sentence of `body` text with one snippet of code in it. It wraps
/// between words, and the snippet moves to the next line whole.
#[derive(IntoElement)]
pub struct CodeSentence {
    /// The words before the snippet.
    before: SharedString,
    /// The snippet.
    code: SharedString,
    /// The words after the snippet.
    after: SharedString,
}

impl CodeSentence {
    /// `before`, then `code` as a snippet, then `after`.
    pub fn new(before: impl Into<SharedString>, code: impl Into<SharedString>, after: impl Into<SharedString>) -> Self {
        Self {
            before: before.into(),
            code: code.into(),
            after: after.into(),
        }
    }
}

/// Each word of `words`, as `body` text.
fn words_of(words: &str) -> impl Iterator<Item = Text> {
    words
        .split_whitespace()
        .map(|word| Text::new(TextStyle::Body, word.to_owned()).tone(Tone::Body))
}

impl RenderOnce for CodeSentence {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(WORD_GAP))
            .children(words_of(&self.before))
            .child(InlineCode::new(self.code))
            .children(words_of(&self.after))
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, Render, TestAppContext, WindowAppearance};
    use gpui_base::TextSelectionLayer;

    use super::*;
    use crate::test_support::{bounds, themed_window};

    /// A sentence with a snippet in it, in a column `width` wide.
    struct Page {
        /// How wide the column is.
        width: f32,
    }

    impl Render for Page {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(TextSelectionLayer)
                .child(div().w(px(self.width)).child(CodeSentence::new(
                    "loaf is installed with Flatpak. Use ",
                    "flatpak update",
                    " to update it.",
                )))
        }
    }

    #[gpui::test]
    fn the_words_and_the_snippet_share_a_line_that_fits_them(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Page { width: 600.0 });
        cx.run_until_parked();
        let (first, code, last) = (
            bounds(cx, "text loaf"),
            bounds(cx, "code flatpak update"),
            bounds(cx, "text it."),
        );
        assert!(first.right() < code.left() && code.right() < last.left());
        assert_eq!(first.center().y, last.center().y);
        assert!(code.top() >= first.top() && code.bottom() <= first.bottom());
    }

    #[gpui::test]
    fn a_snippet_that_doesnt_fit_moves_to_the_next_line_whole(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Page { width: 150.0 });
        cx.run_until_parked();
        let (first, code) = (bounds(cx, "text loaf"), bounds(cx, "code flatpak update"));
        assert!(code.top() >= first.bottom());
        // One line tall: it was moved, not broken.
        assert!(code.size.height <= first.size.height);
    }
}
