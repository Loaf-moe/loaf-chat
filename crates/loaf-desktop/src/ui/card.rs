//! The design system's Card: a `surface` container on `bg`.

use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::ui::focus_ring::focus_ring;
use crate::ui::motion::feel::{Frame, use_feel};
use crate::ui::text::TextStyle;
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_XL, SPACE_4, SPACE_6, SPACE_8, Scheme};

/// Where the accent bar sits: out over the card's hairline edge.
const OVER_EDGE: gpui::Pixels = px(-1.0);

/// What a click runs.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How much room a card leaves around its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardPadding {
    /// None: each part of the content brings its own.
    None,
    /// `space-4`.
    Sm,
    /// `space-6`.
    #[default]
    Md,
    /// `space-8`.
    Lg,
}

/// A container grouping related content.
#[derive(IntoElement)]
pub struct Card {
    /// Identifies it for its state and tests.
    id: ElementId,
    /// What it holds.
    content: AnyElement,
    /// The room around the content.
    padding: CardPadding,
    /// Floats above others on `shadow-md`.
    elevated: bool,
    /// The one card on a screen that wants attention: a bar across its top.
    accent: bool,
    /// When the whole card is one action: what a click runs.
    on_click: Option<OnClick>,
}

impl Card {
    /// A card holding `content`.
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            content: content.into_any_element(),
            padding: CardPadding::Md,
            elevated: false,
            accent: false,
            on_click: None,
        }
    }

    /// Sets the room around the content.
    #[must_use]
    pub const fn padding(mut self, padding: CardPadding) -> Self {
        self.padding = padding;
        self
    }

    /// Floats it above others.
    #[must_use]
    pub const fn elevated(mut self) -> Self {
        self.elevated = true;
        self
    }

    /// Marks it as the one card that wants attention.
    #[must_use]
    pub const fn accent(mut self) -> Self {
        self.accent = true;
        self
    }

    /// Makes the whole card one action running `handler`; it lifts on hover.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let feel = use_feel(&self.id, window, cx);
        let frame = Frame::now(&feel, window, cx);
        let resting = if self.elevated {
            scheme.shadow_md
        } else {
            scheme.shadow_sm
        };
        let interactive = self.on_click.is_some();
        let shadow = if interactive {
            frame.lifted_shadow(resting, scheme.shadow_lg)
        } else {
            resting
        };
        let mut focused = focus_ring(&scheme);
        focused.push(shadow.into());
        let (name, bar) = (self.id.clone(), self.id.clone());
        let padding = match self.padding {
            CardPadding::None => px(0.0),
            CardPadding::Sm => SPACE_4,
            CardPadding::Md => SPACE_6,
            CardPadding::Lg => SPACE_8,
        };
        TextStyle::Body
            .apply(div())
            .id(self.id)
            .debug_selector(move || format!("card {name}"))
            .relative()
            .p(padding)
            .rounded(RADIUS_XL)
            .bg(scheme.surface)
            .border(LINE_HAIRLINE)
            .border_color(scheme.border)
            .text_color(scheme.ink_body)
            .shadow(vec![shadow.into()])
            .when(interactive, |card| card.top(frame.lift()))
            .when_some(self.on_click, |card, handler| {
                card.cursor_pointer()
                    .tab_stop(true)
                    .focus_visible(move |style| style.shadow(focused))
                    .on_hover(move |hovered, _, cx| {
                        feel.update(cx, |feel, cx| {
                            feel.hover(*hovered);
                            cx.notify();
                        });
                    })
                    .on_click(handler)
            })
            .when(self.accent, |card| {
                card.child(
                    div()
                        .debug_selector(move || format!("card {bar} accent bar"))
                        .absolute()
                        .top(OVER_EDGE)
                        .left(OVER_EDGE)
                        .right(OVER_EDGE)
                        .h(px(3.0))
                        .rounded_t(RADIUS_XL)
                        .bg(scheme.accent),
                )
            })
            .child(self.content)
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, WindowAppearance, div, px};

    use super::*;
    use crate::test_support::themed_window;

    /// A plain card and an accent card.
    struct Cards;

    impl Render for Cards {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w_80()
                .child(Card::new("plain", "hello"))
                .child(Card::new("wants", "look here").accent())
        }
    }

    #[gpui::test]
    fn only_the_accent_card_has_its_bar(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Cards);
        cx.run_until_parked();
        let card = cx.debug_bounds("card wants").unwrap();
        let bar = cx.debug_bounds("card wants accent bar").unwrap();
        assert_eq!(
            (bar.top(), bar.size.width, bar.size.height),
            (card.top(), card.size.width, px(3.0))
        );
        assert!(cx.debug_bounds("card plain accent bar").is_none());
    }
}
