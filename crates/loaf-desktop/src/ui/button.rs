//! Pills and text links: the red primary, the white secondary, the link.

use gpui::{
    App, BoxShadow, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _, px,
};

use crate::ui::theme::Scheme;

/// The label of a button that runs what failed again.
pub const TRY_AGAIN: &str = "try again";

/// What a click runs.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How a button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The one red action on a screen.
    Primary,
    /// A white pill beside the primary.
    Secondary,
    /// Underlined text.
    Link,
}

/// A button in one of the three loaf styles.
#[derive(IntoElement)]
pub struct Button {
    /// Identifies it for clicks and tests.
    id: ElementId,
    /// Its words.
    label: SharedString,
    /// How it looks.
    kind: Kind,
    /// Greyed out and ignoring clicks.
    disabled: bool,
    /// What a click runs.
    on_click: Option<OnClick>,
}

impl Button {
    /// The red pill.
    pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, label, Kind::Primary)
    }

    /// The white pill.
    pub fn secondary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, label, Kind::Secondary)
    }

    /// Underlined text.
    pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, label, Kind::Link)
    }

    /// A button of `kind`.
    fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            disabled: false,
            on_click: None,
        }
    }

    /// Greys it out; clicks do nothing.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `handler` on a click, unless disabled.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        let base = div()
            .id(self.id)
            .debug_selector(|| format!("button {}", self.label))
            .text_sm();
        let styled = match self.kind {
            Kind::Primary | Kind::Secondary => {
                let pill = base
                    .w_full()
                    .flex()
                    .justify_center()
                    .py(px(10.0))
                    .px(px(16.0))
                    .rounded_full();
                match (self.kind, self.disabled) {
                    (Kind::Primary, false) => pill
                        .bg(theme.accent)
                        .text_color(theme.on_accent)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .shadow(vec![BoxShadow {
                            color: theme.shadow_accent.color,
                            offset: point(px(0.0), px(4.0)),
                            blur_radius: px(16.0),
                            spread_radius: px(0.0),
                            inset: false,
                        }]),
                    (Kind::Secondary, false) => pill
                        .bg(theme.surface)
                        .text_color(theme.ink)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .border_1()
                        .border_color(theme.border_strong),
                    (Kind::Primary | Kind::Secondary | Kind::Link, true) | (Kind::Link, false) => pill
                        .bg(theme.border_strong)
                        .text_color(theme.ink_body)
                        .font_weight(gpui::FontWeight::SEMIBOLD),
                }
            }
            Kind::Link => base
                .py(px(4.0))
                .text_color(theme.ink_body)
                .underline()
                .when(self.disabled, |link| link.opacity(0.5)),
        };
        let styled = styled.child(self.label);
        match (self.on_click, self.disabled) {
            (Some(handler), false) => styled.cursor_pointer().on_click(handler),
            (Some(_) | None, true) | (None, false) => styled,
        }
    }
}
