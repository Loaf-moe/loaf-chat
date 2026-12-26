//! The design system's type styles, and text set in them.

use crate::ui::icon::IconName;
use gpui::{
    App, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;

use crate::ui::fonts;
use crate::ui::theme::{ICON_SM, SPACE_2, Scheme};

/// One of the design system's type styles. Letter spacing is left out: GPUI
/// text has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextStyle {
    /// Lora 48/52: a marketing hero, one per page.
    DisplayXl,
    /// Lora 36/42: marketing and onboarding page titles.
    DisplayLg,
    /// Lora 28/34: section headings, empty states, big numbers.
    DisplayMd,
    /// Lora 22/28: screen and dialog titles, names on profiles.
    TitleLg,
    /// Outfit 18/24 semibold: card titles, list section headers.
    TitleMd,
    /// Outfit 15/20 semibold: row titles, sender names, field labels.
    TitleSm,
    /// Outfit 17/26: long-form reading.
    BodyLg,
    /// Outfit 15/22: default text.
    Body,
    /// Outfit 13/18: secondary lines, hints, error text under a field.
    BodySm,
    /// Outfit 13/16 semibold: small buttons, badges, tabs.
    Label,
    /// Outfit 11/14 medium: counts in badges.
    Caption,
    /// Plex Mono 13/20: code, server names, error codes.
    Code,
    /// Plex Mono 11/14 medium, uppercase: meta labels above sections.
    Eyebrow,
}

/// What a [`TextStyle`] sets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    /// The font family.
    pub family: &'static str,
    /// The font size.
    pub size: Pixels,
    /// The line height.
    pub line_height: Pixels,
    /// The weight.
    pub weight: FontWeight,
    /// Whether the text shows in capitals.
    pub uppercase: bool,
}

impl Face {
    /// A face in `family`, `size` over `line_height`, at `weight`.
    const fn new(family: &'static str, size: f32, line_height: f32, weight: FontWeight) -> Self {
        Self {
            family,
            size: px(size),
            line_height: px(line_height),
            weight,
            uppercase: false,
        }
    }
}

impl TextStyle {
    /// The face this style sets.
    #[must_use]
    pub const fn face(self) -> Face {
        match self {
            Self::DisplayXl => Face::new(fonts::DISPLAY, 48.0, 52.0, FontWeight::SEMIBOLD),
            Self::DisplayLg => Face::new(fonts::DISPLAY, 36.0, 42.0, FontWeight::SEMIBOLD),
            Self::DisplayMd => Face::new(fonts::DISPLAY, 28.0, 34.0, FontWeight::SEMIBOLD),
            Self::TitleLg => Face::new(fonts::DISPLAY, 22.0, 28.0, FontWeight::SEMIBOLD),
            Self::TitleMd => Face::new(fonts::BODY, 18.0, 24.0, FontWeight::SEMIBOLD),
            Self::TitleSm => Face::new(fonts::BODY, 15.0, 20.0, FontWeight::SEMIBOLD),
            Self::BodyLg => Face::new(fonts::BODY, 17.0, 26.0, FontWeight::NORMAL),
            Self::Body => Face::new(fonts::BODY, 15.0, 22.0, FontWeight::NORMAL),
            Self::BodySm => Face::new(fonts::BODY, 13.0, 18.0, FontWeight::NORMAL),
            Self::Label => Face::new(fonts::BODY, 13.0, 16.0, FontWeight::SEMIBOLD),
            Self::Caption => Face::new(fonts::BODY, 11.0, 14.0, FontWeight::MEDIUM),
            Self::Code => Face::new(fonts::MONO, 13.0, 20.0, FontWeight::NORMAL),
            Self::Eyebrow => {
                let mut face = Face::new(fonts::MONO, 11.0, 14.0, FontWeight::MEDIUM);
                face.uppercase = true;
                face
            }
        }
    }

    /// Sets `element`'s family, size, line height and weight to this style's.
    pub fn apply<E>(self, element: E) -> E
    where
        E: Styled,
    {
        let face = self.face();
        element
            .font_family(face.family)
            .text_size(face.size)
            .line_height(face.line_height)
            .font_weight(face.weight)
    }

    /// `text` as this style shows it: in capitals for an eyebrow.
    #[must_use]
    pub fn cased(self, text: SharedString) -> SharedString {
        if self.face().uppercase {
            text.to_uppercase().into()
        } else {
            text
        }
    }
}

/// The colour text takes from the scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// Headings and strong text.
    #[default]
    Ink,
    /// Body copy.
    Body,
    /// Hints, timestamps, the quiet half of a name.
    Muted,
    /// Text on an ink panel.
    OnInk,
    /// The emphasised word.
    Accent,
    /// Error text.
    Danger,
    /// Success text.
    Success,
    /// Warning text.
    Warning,
}

impl Tone {
    /// This tone's colour in `scheme`.
    #[must_use]
    pub const fn color(self, scheme: &Scheme) -> Hsla {
        match self {
            Self::Ink => scheme.ink,
            Self::Body => scheme.ink_body,
            Self::Muted => scheme.ink_muted,
            Self::OnInk => scheme.on_ink,
            Self::Accent => scheme.accent,
            Self::Danger => scheme.danger,
            Self::Success => scheme.success,
            Self::Warning => scheme.warning,
        }
    }
}

/// Text in one style and tone.
#[derive(IntoElement)]
pub struct Text {
    /// The type style.
    style: TextStyle,
    /// The colour.
    tone: Tone,
    /// The words.
    words: SharedString,
    /// The icon before the words.
    lead: Option<IconName>,
}

impl Text {
    /// `text` in `style`, in ink.
    pub fn new(style: TextStyle, text: impl Into<SharedString>) -> Self {
        Self {
            style,
            tone: Tone::Ink,
            words: text.into(),
            lead: None,
        }
    }

    /// Draws `icon` before the words, in their colour.
    #[must_use]
    pub const fn lead(mut self, icon: IconName) -> Self {
        self.lead = Some(icon);
        self
    }

    /// Sets the colour.
    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Text {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let words = self.words.clone();
        let lead_words = words.clone();
        let text = self.style.cased(self.words);
        let ink = self.tone.color(&scheme);
        self.style
            .apply(div())
            .debug_selector(move || format!("text {words}"))
            .text_color(ink)
            .when_some(self.lead, |words, icon| {
                words.flex().items_center().gap(SPACE_2).child(
                    div()
                        .debug_selector(move || format!("text {lead_words} lead"))
                        .flex_none()
                        .child(Icon::new(icon).size(ICON_SM).text_color(ink)),
                )
            })
            .child(text)
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, FontWeight, Render, TestAppContext, WindowAppearance, px};
    use serde_json::Value;

    use super::*;
    use crate::test_support::{bounds, themed_window};
    use crate::ui::fonts;

    /// A title led by the monitor.
    struct Led;

    impl Render for Led {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .child(Text::new(TextStyle::TitleSm, "Juno's screen").lead(IconName::Monitor))
        }
    }

    #[gpui::test]
    fn a_lead_icon_is_drawn_at_the_start_of_the_words(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Led);
        cx.run_until_parked();

        let (icon, words) = (bounds(cx, "text Juno's screen lead"), bounds(cx, "text Juno's screen"));

        assert_eq!(icon.left(), words.left());
        assert!(
            icon.size.width > px(0.0) && icon.right() < words.right(),
            "{icon:?} in {words:?}"
        );
    }

    /// The style a type token names; a token with no style fails by name.
    fn style(name: &str) -> TextStyle {
        match name {
            "display-xl" => TextStyle::DisplayXl,
            "display-lg" => TextStyle::DisplayLg,
            "display-md" => TextStyle::DisplayMd,
            "title-lg" => TextStyle::TitleLg,
            "title-md" => TextStyle::TitleMd,
            "title-sm" => TextStyle::TitleSm,
            "body-lg" => TextStyle::BodyLg,
            "body" => TextStyle::Body,
            "body-sm" => TextStyle::BodySm,
            "label" => TextStyle::Label,
            "caption" => TextStyle::Caption,
            "code" => TextStyle::Code,
            "eyebrow" => TextStyle::Eyebrow,
            other => panic!("no text style for type token {other}"),
        }
    }

    /// `15px` as pixels.
    fn pixels(text: &Value) -> gpui::Pixels {
        px(text.as_str().unwrap().trim_end_matches("px").parse().unwrap())
    }

    #[test]
    fn type_styles_match_the_design_system() {
        let tokens: Value = serde_json::from_str(include_str!("../../design/tokens.json")).unwrap();
        for group in tokens["type"]["groups"].as_array().unwrap() {
            let family = match group["family"].as_str().unwrap() {
                "display" => fonts::DISPLAY,
                "sans" => fonts::BODY,
                "mono" => fonts::MONO,
                other => panic!("no font for family {other}"),
            };
            for token in group["styles"].as_array().unwrap() {
                let name = token["name"].as_str().unwrap();
                let face = style(name).face();
                assert_eq!(face.family, family, "{name}");
                assert_eq!(face.size, pixels(&token["fontSize"]), "{name}");
                assert_eq!(face.line_height, pixels(&token["lineHeight"]), "{name}");
                let weight = u16::try_from(token["fontWeight"].as_u64().unwrap()).unwrap();
                assert_eq!(face.weight, FontWeight(f32::from(weight)), "{name}");
                // The design system: "The only uppercase in the system."
                assert_eq!(face.uppercase, name == "eyebrow", "{name}");
            }
        }
    }

    #[test]
    fn eyebrows_are_uppercase() {
        assert_eq!(TextStyle::Eyebrow.cased("signed in".into()).as_ref(), "SIGNED IN");
        assert_eq!(TextStyle::Body.cased("signed in".into()).as_ref(), "signed in");
    }
}
