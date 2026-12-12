//! The loaf.moe colour, radius and shadow tokens, for light and dark.

use gpui::{Global, Hsla, Pixels, WindowAppearance, px, rgb, rgba};

/// The tokens every view reads, for the window's current appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// The window's background: toasty cream, or navy at night.
    pub surface: Hsla,
    /// The brand panel beside the form, the same in both appearances.
    pub panel: Hsla,
    /// Text on the brand panel.
    pub panel_text: Hsla,
    /// Headings and field text.
    pub text: Hsla,
    /// Running text.
    pub text_body: Hsla,
    /// Hints and secondary lines.
    pub text_muted: Hsla,
    /// The one red: primary buttons, the italic heading word, focus.
    pub accent: Hsla,
    /// The italic word on the brand panel.
    pub accent_soft: Hsla,
    /// The error note's fill.
    pub accent_wash: Hsla,
    /// The error note's text.
    pub accent_deep: Hsla,
    /// Text on a red button.
    pub on_accent: Hsla,
    /// Fields and secondary buttons.
    pub field: Hsla,
    /// Hairlines and field borders.
    pub border: Hsla,
    /// Secondary button borders and disabled fills.
    pub border_strong: Hsla,
    /// The red glow under primary buttons.
    pub accent_glow: Hsla,
    /// The focus ring around a field.
    pub focus_ring: Hsla,
    /// The panel's soft red glow.
    pub panel_glow: Hsla,
    /// Cards and fields.
    pub radius_field: Pixels,
    /// Error notes.
    pub radius_note: Pixels,
    /// The logo tile.
    pub radius_tile: Pixels,
}

impl Global for Theme {}

impl Theme {
    /// The tokens for `appearance`; vibrant appearances read as their plain ones.
    #[must_use]
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
        }
    }

    /// Cream, navy ink, one red.
    fn light() -> Self {
        Self {
            surface: rgb(0x00FF_F7ED).into(),
            panel: rgb(0x0000_3049).into(),
            panel_text: rgb(0x00FF_F7ED).into(),
            text: rgb(0x0000_3049).into(),
            text_body: rgb(0x0033_596D).into(),
            text_muted: rgb(0x006B_7280).into(),
            accent: rgb(0x00D6_2828).into(),
            accent_soft: rgb(0x00EB_9494).into(),
            accent_wash: rgb(0x00F9_DFDF).into(),
            accent_deep: rgb(0x00A3_0000).into(),
            on_accent: rgb(0x00FF_FFFF).into(),
            field: rgb(0x00FF_FFFF).into(),
            border: rgb(0x00E5_E7EB).into(),
            border_strong: rgb(0x00D9_E0E4).into(),
            accent_glow: rgba(0xD628_2859).into(),
            focus_ring: rgba(0xD628_281F).into(),
            panel_glow: rgba(0xD628_2847).into(),
            radius_field: px(12.0),
            radius_note: px(10.0),
            radius_tile: px(12.0),
        }
    }

    /// Navy surfaces with cream ink; the panel and red stay.
    fn dark() -> Self {
        Self {
            surface: rgb(0x0000_0016).into(),
            text: rgb(0x00FF_F7ED).into(),
            text_body: rgb(0x00D9_E0E4).into(),
            text_muted: rgb(0x0080_98A4).into(),
            accent_wash: rgba(0xD628_2833).into(),
            accent_deep: rgb(0x00F9_DFDF).into(),
            field: rgb(0x0000_243A).into(),
            border: rgb(0x0033_596D).into(),
            border_strong: rgb(0x0033_596D).into(),
            ..Self::light()
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Hsla, WindowAppearance, rgb};

    use super::Theme;

    #[test]
    fn light_and_dark_tokens() {
        let light = Theme::for_appearance(WindowAppearance::Light);
        assert_eq!(light.surface, Hsla::from(rgb(0x00FF_F7ED)));
        assert_eq!(light.accent, Hsla::from(rgb(0x00D6_2828)));
        assert_eq!(light.panel, Hsla::from(rgb(0x0000_3049)));

        let dark = Theme::for_appearance(WindowAppearance::Dark);
        assert_eq!(dark.surface, Hsla::from(rgb(0x0000_0016)));
        assert_eq!(dark.panel, light.panel);
    }
}
