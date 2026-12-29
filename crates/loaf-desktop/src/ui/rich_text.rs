//! A message's formatted text, set in Loaf's type and colours.

use alloc::collections::BTreeSet;
use alloc::sync::Arc;

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StyleRefinement, Styled as _, Window, div, rems,
};
use gpui_base::{TextView, TextViewStyle};
use loaf_core::session::UserId;
use loaf_core::timeline::{Formatted, person_linked};

use crate::ui::text::{TextStyle, Tone};
use crate::ui::theme::{RADIUS_SM, Scheme};

/// What a click on a covered spoiler does, given its number.
pub type OnReveal = Arc<dyn Fn(usize, &mut App) + Send + Sync>;

/// What a click on a person's name or mention does, given who.
pub type OnPerson = Arc<dyn Fn(UserId, &mut Window, &mut App) + Send + Sync>;

/// Which of formatted text's spoilers show, and what a click on a covered
/// one does.
#[derive(Clone)]
pub struct Spoilers {
    /// The numbers of the spoilers shown; the rest are covered.
    revealed: BTreeSet<usize>,
    /// What a click on a covered one does.
    on_reveal: OnReveal,
}

impl Spoilers {
    /// The spoilers numbered in `revealed` shown, a click on another
    /// handed to `on_reveal`.
    #[must_use]
    pub fn new(revealed: BTreeSet<usize>, on_reveal: OnReveal) -> Self {
        Self { revealed, on_reveal }
    }
}

/// Formatted text: paragraphs, quotes, lists, headings, code and links,
/// selectable, with links that open in the browser, links to people that
/// go to its person handler when it has one, and spoilers covered until
/// clicked. Tests find it by `rich-text {name}`, and its HTML by
/// `rich-text {name}: {html}`.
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
    /// Its type; `None` takes its parent's.
    text_style: Option<TextStyle>,
    /// What a click on a covered spoiler does.
    on_reveal: OnReveal,
    /// What a click on a link to a person does; without one, it opens in
    /// the browser.
    on_person: Option<OnPerson>,
}

impl RichText {
    /// `formatted` in body type and ink, as `id`, named `name`, with its
    /// spoilers as `spoilers` has them.
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        formatted: &Formatted,
        spoilers: &Spoilers,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            html: formatted.html(|spoiler| spoilers.revealed.contains(&spoiler)).into(),
            tone: Tone::Ink,
            text_style: Some(TextStyle::Body),
            on_reveal: Arc::clone(&spoilers.on_reveal),
            on_person: None,
        }
    }

    /// Hands a click on a link to a person to `on_person`.
    #[must_use]
    pub fn on_person(mut self, on_person: Option<OnPerson>) -> Self {
        self.on_person = on_person;
        self
    }

    /// Sets the colour of its words.
    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// Sets its words in the type of what holds it, not body type.
    #[must_use]
    pub const fn inherit_type(mut self) -> Self {
        self.text_style = None;
        self
    }
}

impl RenderOnce for RichText {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let dark = gpui_component::Theme::global(cx).mode.is_dark();
        let name = self.name;
        let (on_reveal, on_person) = (self.on_reveal, self.on_person);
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
            .with_spoiler(scheme.ink_muted)
            .with_mention_style(
                StyleRefinement::default()
                    .bg(scheme.accent_soft)
                    .text_color(scheme.accent_strong)
                    .rounded(RADIUS_SM),
            )
            .with_own_mention_style(
                StyleRefinement::default()
                    .bg(scheme.accent)
                    .text_color(scheme.on_accent),
            )
            .with_paragraph_gap(rems(0.5))
            .with_blockquote_style(quote);
        let (named, html) = (name.clone(), self.html.clone());
        let view = TextView::html(self.id, self.html)
            .style(style)
            .on_link_click(move |url, _, window, cx| {
                let person = on_person.as_ref().and_then(|on| Some((on, person_linked(url)?)));
                match (spoiler_of(url), person) {
                    (Some(spoiler), _) => on_reveal(spoiler, cx),
                    (None, Some((on_person, user))) => on_person(user, window, cx),
                    (None, None) => cx.open_url(url),
                }
            });
        self.text_style
            .map_or_else(div, |text_style| text_style.apply(div()))
            .debug_selector(move || format!("rich-text {name}"))
            .w_full()
            .min_w_0()
            .child(
                div()
                    .debug_selector(move || format!("rich-text {named}: {html}"))
                    .child(view),
            )
    }
}

/// The number of the covered spoiler a link to `url` reveals; `None` for
/// a link elsewhere.
fn spoiler_of(url: &str) -> Option<usize> {
    url.strip_prefix("#spoiler-")?.parse().ok()
}
