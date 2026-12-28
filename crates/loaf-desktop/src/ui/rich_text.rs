//! A message's formatted text, set in Loaf's type and colours.

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StyleRefinement, Styled as _, Window, div, rems,
};
use gpui_base::{TextView, TextViewStyle};
use loaf_core::timeline::Formatted;

use crate::ui::text::{TextStyle, Tone};
use crate::ui::theme::Scheme;

/// Formatted text: paragraphs, quotes, lists, headings, code and links,
/// selectable, with links that open in the browser. Tests find it by
/// `rich-text {name}`.
#[derive(IntoElement)]
pub struct RichText {
    /// Names it in the window's selection.
    id: ElementId,
    /// Names it to tests.
    name: SharedString,
    /// What it says, as HTML Loaf allows.
    html: SharedString,
    /// The colour of its words.
    tone: Tone,
}

impl RichText {
    /// `formatted` in body type and ink, as `id`, named `name`.
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>, formatted: &Formatted) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            html: formatted.html().to_owned().into(),
            tone: Tone::Ink,
        }
    }

    /// Sets the colour of its words.
    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for RichText {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let dark = gpui_component::Theme::global(cx).mode.is_dark();
        let name = self.name;
        let quote = StyleRefinement::default()
            .border_color(scheme.accent)
            .text_color(self.tone.color(&scheme));
        let style = TextViewStyle::default()
            .with_dark(dark)
            .with_foreground(self.tone.color(&scheme))
            .with_muted_foreground(scheme.ink_muted)
            .with_link(scheme.accent)
            .with_selection(scheme.selection)
            .with_code_background(scheme.surface_sunken)
            .with_border(scheme.border)
            .with_paragraph_gap(rems(0.5))
            .with_blockquote_style(quote);
        TextStyle::Body
            .apply(div())
            .debug_selector(move || format!("rich-text {name}"))
            .w_full()
            .min_w_0()
            .child(TextView::html(self.id, self.html).style(style))
    }
}
