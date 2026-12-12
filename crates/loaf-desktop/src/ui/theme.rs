//! The loaf.moe colour, radius and shadow tokens, for light and dark.

use alloc::rc::Rc;

use gpui::{App, Global, Hsla, Pixels, SharedString, WindowAppearance, px, rgb, rgba};
use gpui_component::{Colorize as _, ThemeConfig, ThemeConfigColors, ThemeMode, ThemeRegistry};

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

impl From<&Theme> for ThemeConfigColors {
    /// The colours Loaf has tokens for. gpui-component derives the rest from
    /// them (lists from the background, hover shades by blending) when it
    /// applies the theme.
    fn from(theme: &Theme) -> Self {
        // ponytail: `to_hex` truncates, so a colour can land one step in 255
        // below Loaf's; round instead if anyone ever sees it.
        let hex = |color: Hsla| Some(SharedString::from(color.to_hex()));
        let mut colors = Self::default();
        // Surfaces and text.
        colors.background = hex(theme.surface);
        colors.foreground = hex(theme.text);
        colors.muted = hex(theme.field);
        colors.muted_foreground = hex(theme.text_muted);
        colors.popover = hex(theme.field);
        colors.popover_foreground = hex(theme.text);
        colors.title_bar = hex(theme.surface);
        colors.title_bar_border = hex(theme.border);
        colors.window_border = hex(theme.border_strong);
        colors.border = hex(theme.border);
        colors.input = hex(theme.border);
        // Focus, selection and links.
        colors.ring = hex(theme.accent);
        colors.caret = hex(theme.accent);
        colors.selection = hex(theme.focus_ring);
        colors.link = hex(theme.accent);
        // Hover fills on menu and list items.
        colors.accent = hex(theme.accent_wash);
        colors.accent_foreground = hex(theme.text);
        // The one red, as primary and as danger.
        colors.primary = hex(theme.accent);
        colors.primary_foreground = hex(theme.on_accent);
        colors.danger = hex(theme.accent);
        colors.danger_foreground = hex(theme.on_accent);
        // Quiet controls: the window buttons, secondary buttons.
        colors.secondary = hex(theme.field);
        colors.secondary_foreground = hex(theme.text);
        // A thumb that shows against the surface.
        colors.scrollbar_thumb = hex(theme.border_strong);
        colors
    }
}

impl Theme {
    /// The tokens for `appearance`; vibrant appearances read as their plain ones.
    #[must_use]
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
        }
    }

    /// Makes Loaf's light and dark themes gpui-component's and applies the
    /// one for the current mode, so its widgets wear Loaf's theme without
    /// styling each one. gpui-component applies the other at each
    /// `Theme::change`.
    pub fn register(cx: &mut App) {
        let light = Rc::new(Self::config(ThemeMode::Light, cx));
        let dark = Rc::new(Self::config(ThemeMode::Dark, cx));
        gpui_component::Theme::update(cx, |theme| {
            theme.light_theme = light;
            theme.dark_theme = dark;
        });
        let mode = gpui_component::Theme::global(cx).mode;
        gpui_component::Theme::change(mode, None, cx);
    }

    /// Wears Loaf's theme for `appearance`: its own tokens, and its
    /// registered gpui-component theme.
    pub fn apply(appearance: WindowAppearance, cx: &mut App) {
        gpui_component::Theme::change(appearance, None, cx);
        cx.set_global(Self::for_appearance(appearance));
    }

    /// Loaf's tokens for `mode` as a gpui-component theme, with
    /// gpui-component's own syntax colours for code.
    fn config(mode: ThemeMode, cx: &App) -> ThemeConfig {
        let registry = ThemeRegistry::global(cx);
        let (tokens, name, stock) = if mode.is_dark() {
            (Self::dark(), "Loaf dark", registry.default_dark_theme())
        } else {
            (Self::light(), "Loaf light", registry.default_light_theme())
        };
        let mut config = ThemeConfig::default();
        config.name = SharedString::from(name);
        config.mode = mode;
        config.highlight.clone_from(&stock.highlight);
        config.colors = ThemeConfigColors::from(&tokens);
        config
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
    use gpui::{Hsla, Rgba, TestAppContext, WindowAppearance, rgb};
    use gpui_component::Colorize as _;

    use super::Theme;

    /// `color` as it comes out of a gpui-component theme config.
    fn through_config(color: Hsla) -> Hsla {
        Rgba::try_from(color.to_hex().as_str()).unwrap().into()
    }

    #[gpui::test]
    fn registering_applies_loafs_theme_at_once(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            Theme::register(cx);
            let colors = gpui_component::Theme::global(cx).colors;
            assert_eq!(colors.background, through_config(Theme::light().surface));
        });
    }

    #[gpui::test]
    fn gpui_component_wears_loafs_theme(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            Theme::register(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                gpui_component::Theme::change(appearance, None, cx);
                let loaf = Theme::for_appearance(appearance);
                let theme = gpui_component::Theme::global(cx);
                let colors = theme.colors;
                assert_eq!(colors.background, through_config(loaf.surface), "{appearance:?}");
                assert_eq!(colors.danger, through_config(loaf.accent), "{appearance:?}");
                assert_eq!(colors.secondary, through_config(loaf.field), "{appearance:?}");
                // Translucent in dark mode.
                assert_eq!(colors.accent, through_config(loaf.accent_wash), "{appearance:?}");
                assert_eq!(
                    colors.scrollbar_thumb,
                    through_config(loaf.border_strong),
                    "{appearance:?}"
                );
                // Derived by gpui-component from the background.
                assert_eq!(colors.list, through_config(loaf.surface), "{appearance:?}");
                // Code keeps the syntax colours of the mode.
                assert_eq!(theme.highlight_theme.appearance, theme.mode, "{appearance:?}");
            }
        });
    }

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
