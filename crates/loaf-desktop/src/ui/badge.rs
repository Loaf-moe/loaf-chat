//! The design system's Badge, its person-status dot, and the unread Count.

use gpui::{
    App, Hsla, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::messages;
use crate::ui::text::TextStyle;
use crate::ui::theme::{LINE_CONTROL, RADIUS_FULL, SPACE_1, Scheme};

/// What a badge means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeTone {
    /// A plain fact: a role, a type.
    #[default]
    Neutral,
    /// New, or needs attention.
    Accent,
    /// An emphasised fact: admin, owner.
    Ink,
    /// Working, verified; a person who is online.
    Success,
    /// Needs a look.
    Warning,
    /// Failed.
    Danger,
}

impl BadgeTone {
    /// The fill and the text colour in `scheme`.
    const fn colors(self, scheme: &Scheme) -> (Hsla, Hsla) {
        match self {
            Self::Neutral => (scheme.neutral_soft, scheme.ink),
            Self::Accent => (scheme.accent_soft, scheme.accent_strong),
            Self::Ink => (scheme.surface_ink, scheme.on_ink),
            Self::Success => (scheme.success_soft, scheme.success),
            Self::Warning => (scheme.warning_soft, scheme.warning),
            Self::Danger => (scheme.danger_soft, scheme.danger),
        }
    }
}

/// A person's status, the one thing a badge's dot reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonStatus {
    /// Online.
    Online,
    /// Busy.
    Busy,
    /// Not verified.
    Unverified,
    /// Offline.
    Offline,
}

/// How a status dot is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    /// A solid dot.
    Filled,
    /// A hollow ring.
    Ring,
}

impl PersonStatus {
    /// The badge tone for the status.
    #[must_use]
    pub const fn tone(self) -> BadgeTone {
        match self {
            Self::Online => BadgeTone::Success,
            Self::Busy => BadgeTone::Accent,
            Self::Unverified => BadgeTone::Warning,
            Self::Offline => BadgeTone::Neutral,
        }
    }

    /// How its dot is drawn.
    #[must_use]
    pub const fn dot(self) -> Dot {
        match self {
            Self::Offline => Dot::Ring,
            Self::Online | Self::Busy | Self::Unverified => Dot::Filled,
        }
    }

    /// The word the badge says.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Online => messages::ONLINE,
            Self::Busy => messages::BUSY,
            Self::Unverified => messages::UNVERIFIED,
            Self::Offline => messages::OFFLINE,
        }
    }
}

/// The side of a status dot.
const DOT: f32 = 7.0;

/// A short status pill, one or two words.
#[derive(IntoElement)]
pub struct Badge {
    /// Its words.
    text: SharedString,
    /// What it means.
    tone: BadgeTone,
    /// 20 tall in `caption`, rather than 24 in `label`.
    small: bool,
    /// The leading dot, for a person's status only.
    dot: Option<Dot>,
}

impl Badge {
    /// A neutral badge saying `text`.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            tone: BadgeTone::Neutral,
            small: false,
            dot: None,
        }
    }

    /// A badge reporting a person's `status`, with its dot.
    #[must_use]
    pub fn status(status: PersonStatus) -> Self {
        Self {
            text: status.word().into(),
            tone: status.tone(),
            small: false,
            dot: Some(status.dot()),
        }
    }

    /// Sets what it means.
    #[must_use]
    pub const fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    /// Makes it the small size.
    #[must_use]
    pub const fn small(mut self, small: bool) -> Self {
        self.small = small;
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (fill, ink) = self.tone.colors(&scheme);
        let (style, height, padding) = if self.small {
            (TextStyle::Caption, px(20.0), px(8.0))
        } else {
            (TextStyle::Label, px(24.0), px(11.0))
        };
        style
            .apply(div())
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_1)
            .h(height)
            .px(padding)
            .rounded(RADIUS_FULL)
            .bg(fill)
            .text_color(ink)
            .when_some(self.dot, |badge, dot| {
                let mark = div().size(px(DOT)).rounded(RADIUS_FULL);
                badge.child(match dot {
                    Dot::Filled => mark.bg(ink),
                    Dot::Ring => mark.border(LINE_CONTROL).border_color(ink),
                })
            })
            .child(self.text)
    }
}

/// The unread counter beside a room: never zero.
#[derive(IntoElement)]
pub struct Count {
    /// How many are unread, 1 or more.
    unread: u32,
    /// A muted room's count: neutral rather than accent.
    quiet: bool,
}

impl Count {
    /// The counter for `unread`; nothing when there are none.
    #[must_use]
    pub const fn new(unread: u32) -> Option<Self> {
        if unread == 0 {
            None
        } else {
            Some(Self { unread, quiet: false })
        }
    }

    /// Shows it quietly, for a muted room.
    #[must_use]
    pub const fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// What it shows: the number, or "99+" past 99.
    #[must_use]
    pub fn text(&self) -> SharedString {
        if self.unread > 99 {
            "99+".into()
        } else {
            self.unread.to_string().into()
        }
    }
}

impl RenderOnce for Count {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (fill, ink) = if self.quiet {
            (scheme.neutral_soft, scheme.ink)
        } else {
            (scheme.accent, scheme.on_accent)
        };
        let text = self.text();
        TextStyle::Caption
            .apply(div())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(18.0))
            .min_w(px(18.0))
            .px(px(5.0))
            .rounded(RADIUS_FULL)
            .bg(fill)
            .text_color(ink)
            .child(text)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_count_of_nothing_is_not_shown() {
        assert!(Count::new(0).is_none());
    }

    #[test]
    fn counts_cap_at_99_plus() {
        assert_eq!(Count::new(1).map(|count| count.text()), Some("1".into()));
        assert_eq!(Count::new(99).map(|count| count.text()), Some("99".into()));
        assert_eq!(Count::new(100).map(|count| count.text()), Some("99+".into()));
    }
}
