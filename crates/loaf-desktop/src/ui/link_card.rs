//! A link's preview card: the site, the page's title and words, and its
//! image, under the link.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::ui::picture::Picture;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_MD, SPACE_1, SPACE_2, SPACE_3, Scheme};

/// The widest a card is drawn.
const WIDEST: gpui::Pixels = px(432.0);

/// The accent bar down the card's left edge.
const BAR: gpui::Pixels = px(3.0);

/// What the page's description shows at most.
const DESCRIPTION_LINES: usize = 2;

/// A preview of the page a link leads to.
#[derive(Clone, IntoElement)]
pub struct LinkCard {
    /// What names it: its message's id.
    id: SharedString,
    /// The site's name.
    site: Option<SharedString>,
    /// The page's title.
    title: Option<SharedString>,
    /// What the page says of itself.
    description: Option<SharedString>,
    /// The page's image.
    picture: Option<Picture>,
}

impl LinkCard {
    /// The card of message `id`'s link: `site`, `title` and `description`,
    /// those it has, over `picture`.
    pub fn new(
        id: impl Into<SharedString>,
        site: Option<SharedString>,
        title: Option<SharedString>,
        description: Option<SharedString>,
        picture: Option<Picture>,
    ) -> Self {
        Self {
            id: id.into(),
            site,
            title,
            description,
            picture,
        }
    }
}

impl RenderOnce for LinkCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let id = self.id;
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .py(SPACE_2)
            .px(SPACE_3)
            .when_some(self.site, |card, site| {
                card.child(Text::new(TextStyle::Caption, site).tone(Tone::Muted))
            })
            .when_some(self.title, |card, title| card.child(Text::new(TextStyle::Label, title)))
            .when_some(self.description, |card, words| {
                card.child(
                    div()
                        .line_clamp(DESCRIPTION_LINES)
                        .child(Text::new(TextStyle::BodySm, words).tone(Tone::Body)),
                )
            })
            .when_some(self.picture, |card, picture| {
                card.child(div().pt(SPACE_1).child(picture))
            });
        div()
            .debug_selector(move || format!("link-card {id}"))
            .mt(SPACE_1)
            .max_w(WIDEST)
            .flex()
            .overflow_hidden()
            .rounded(RADIUS_MD)
            .bg(scheme.surface_sunken)
            .border(LINE_HAIRLINE)
            .border_color(scheme.border)
            .child(div().flex_none().w(BAR).bg(scheme.accent))
            .child(words)
    }
}
