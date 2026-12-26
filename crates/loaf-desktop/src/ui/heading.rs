//! A display heading that may give its last word the emphasis: Lora italic
//! at weight 500 in `accent`.

use gpui::{
    App, FontStyle, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, StyledText, Window, div,
};

use crate::ui::text::TextStyle;
use crate::ui::theme::Scheme;

/// A display heading, with one emphasised word at its end.
#[derive(IntoElement)]
pub struct Heading {
    /// One of the display styles.
    style: TextStyle,
    /// The words before the emphasis, or the whole heading.
    text: SharedString,
    /// The word the line lands on, if it's emphasised.
    emphasis: Option<SharedString>,
    /// Sits on an ink panel: `on-ink` with `accent-on-ink`.
    on_ink: bool,
}

impl Heading {
    /// The heading `text` in `style`.
    pub fn new(style: TextStyle, text: impl Into<SharedString>) -> Self {
        Self {
            style,
            text: text.into(),
            emphasis: None,
            on_ink: false,
        }
    }

    /// Ends the heading with `word`, emphasised.
    #[must_use]
    pub fn emphasis(mut self, word: impl Into<SharedString>) -> Self {
        self.emphasis = Some(word.into());
        self
    }

    /// Colours it for an ink panel.
    #[must_use]
    pub const fn on_ink(mut self) -> Self {
        self.on_ink = true;
        self
    }
}

impl RenderOnce for Heading {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (ink, accent) = if self.on_ink {
            (scheme.on_ink, scheme.accent_on_ink)
        } else {
            (scheme.ink, scheme.accent)
        };
        let (named_text, named_emphasis) = (self.text.clone(), self.emphasis.clone());
        let heading = self
            .style
            .apply(div())
            .debug_selector(move || match named_emphasis {
                Some(word) => format!("heading {named_text} {word}"),
                None => format!("heading {named_text}"),
            })
            .text_color(ink);
        let Some(word) = self.emphasis else {
            return heading.child(self.text);
        };
        let whole = format!("{} {word}", self.text);
        let start = whole.len().saturating_sub(word.len());
        let emphasis = HighlightStyle {
            color: Some(accent),
            font_weight: Some(FontWeight::MEDIUM),
            font_style: Some(FontStyle::Italic),
            ..HighlightStyle::default()
        };
        let end = whole.len();
        heading.child(StyledText::new(whole).with_highlights([(start..end, emphasis)]))
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, WindowAppearance, div};

    use super::*;
    use crate::test_support::themed_window;

    /// The sign-in panel's heading.
    struct Waiting;

    impl Render for Waiting {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().child(Heading::new(TextStyle::DisplayMd, "your crew is").emphasis("waiting"))
        }
    }

    #[gpui::test]
    fn a_heading_with_an_emphasised_word_draws_them_as_one_line(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Waiting);
        cx.run_until_parked();
        let heading = cx.debug_bounds("heading your crew is waiting").unwrap();
        assert!(heading.size.width > gpui::px(0.0), "{heading:?}");
        assert_eq!(heading.size.height, TextStyle::DisplayMd.face().line_height);
    }
}
