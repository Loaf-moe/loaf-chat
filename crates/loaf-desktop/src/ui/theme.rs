//! Loaf's themes and the design system's tokens. A theme is a pair of colour
//! schemes, light and dark; the window wears the variant for the system's
//! appearance. Tokens that every theme shares are constants.

use alloc::rc::Rc;

use gpui::{App, BoxShadow, Global, Hsla, Pixels, SharedString, WindowAppearance, point, px, rgb, rgba};
use gpui_component::{Colorize as _, ThemeConfig, ThemeConfigColors, ThemeMode, ThemeRegistry};

use crate::ui::fonts;

mod tokens;

pub use tokens::*;

/// One of the design system's shadows: straight down, no spread.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    /// Its colour, with its alpha.
    pub color: Hsla,
    /// How far down it falls.
    pub y: Pixels,
    /// How far it blurs.
    pub blur: Pixels,
    /// Drawn inside the shape: the resting input's well.
    pub inset: bool,
}

impl Shadow {
    /// A shadow `y` down, blurred `blur`, in `color` (`0xRRGGBBAA`).
    fn new(color: u32, y: f32, blur: f32) -> Self {
        Self {
            color: rgba(color).into(),
            y: px(y),
            blur: px(blur),
            inset: false,
        }
    }

    /// The same shadow drawn inside the shape.
    const fn inside(mut self) -> Self {
        self.inset = true;
        self
    }
}

impl From<Shadow> for BoxShadow {
    fn from(shadow: Shadow) -> Self {
        Self {
            color: shadow.color,
            offset: point(px(0.0), shadow.y),
            blur_radius: shadow.blur,
            spread_radius: px(0.0),
            inset: shadow.inset,
        }
    }
}

/// One colour scheme: the light or the dark variant of a theme. Every field
/// is the design system's token of the same name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scheme {
    /// Page and window background.
    pub bg: Hsla,
    /// Cards, sheets, inputs, menus: anything on `bg`.
    pub surface: Hsla,
    /// Wells and tracks: tab bars, code, disabled fields.
    pub surface_sunken: Hsla,
    /// Hover fill of a row on `surface`: a message.
    pub surface_hover: Hsla,
    /// Bold inverse panels and the secondary button.
    pub surface_ink: Hsla,
    /// Hover and pressed fill of anything on `surface_ink`.
    pub surface_ink_hover: Hsla,
    /// Quiet fills: neutral badges, ghost hover, info banners, selected rows.
    pub neutral_soft: Hsla,
    /// Headings and strong text.
    pub ink: Hsla,
    /// Body copy.
    pub ink_body: Hsla,
    /// Timestamps, hints, placeholders.
    pub ink_muted: Hsla,
    /// Text and icons on `surface_ink`.
    pub on_ink: Hsla,
    /// Decorative hairlines: card edges, dividers.
    pub border: Hsla,
    /// Control edges that carry meaning.
    pub border_strong: Hsla,
    /// The focus ring.
    pub focus: Hsla,
    /// The one terracotta.
    pub accent: Hsla,
    /// Hover fill of `accent`; text on `accent_soft`.
    pub accent_strong: Hsla,
    /// Tinted fill behind `accent_strong` text.
    pub accent_soft: Hsla,
    /// Text and icons on `accent`.
    pub on_accent: Hsla,
    /// The emphasised heading word on `surface_ink`.
    pub accent_on_ink: Hsla,
    /// The dim layer over the window behind a dialog.
    pub scrim: Hsla,
    /// Selected text's highlight.
    pub selection: Hsla,
    /// Selected text.
    pub on_selection: Hsla,
    /// Success text and icons.
    pub success: Hsla,
    /// Fill behind success text.
    pub success_soft: Hsla,
    /// Warning text and icons.
    pub warning: Hsla,
    /// Fill behind warning text.
    pub warning_soft: Hsla,
    /// Error text, error edges and destructive actions.
    pub danger: Hsla,
    /// Fill behind danger text.
    pub danger_soft: Hsla,
    /// The app icon tile.
    pub logo_tile: Hsla,
    /// The cat on the app icon tile.
    pub logo_glyph: Hsla,
    /// The dot on the app icon tile.
    pub logo_dot: Hsla,
    /// Both logo dots when the logo sits on an ink panel.
    pub logo_dot_on_ink: Hsla,
    /// Resting cards, the selected tab, the switch knob.
    pub shadow_sm: Shadow,
    /// Elevated cards, menus, popovers.
    pub shadow_md: Shadow,
    /// Hovered interactive cards, sheets.
    pub shadow_lg: Shadow,
    /// Dialogs.
    pub shadow_xl: Shadow,
    /// Under the primary button and the accent icon button.
    pub shadow_accent: Shadow,
    /// Resting inputs and unchecked checkboxes.
    pub shadow_inset: Shadow,
}

impl Global for Scheme {}

/// A theme: a named pair of colour schemes. The window wears the light or the
/// dark one to match the system.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// The theme's name, as people pick it.
    pub name: &'static str,
    /// The variant for light appearances.
    pub light: Scheme,
    /// The variant for dark appearances.
    pub dark: Scheme,
}

/// The theme the app wears.
impl Global for Theme {}

/// The palette's deepest forest green, the same in both appearances: the
/// ground of a screen share and of the name on a video tile.
#[must_use]
pub fn forest_900() -> Hsla {
    color(0x000f_1f18)
}

/// The brand cream, the same in both appearances: the name on a video
/// tile.
#[must_use]
pub fn cream_100() -> Hsla {
    color(0x00f7_f5ea)
}

/// A colour from `0xRRGGBB`.
fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Theme {
    /// Matcha: forest ink, one terracotta, pale tea cream; deep forest at night.
    #[must_use]
    pub fn matcha() -> Self {
        Self {
            name: "Matcha",
            light: Scheme {
                bg: color(0x00f7_f5ea),
                surface: color(0x00ff_ffff),
                surface_sunken: color(0x00ec_ead9),
                surface_hover: color(0x00f7_f5ea),
                surface_ink: color(0x001f_3a2d),
                surface_ink_hover: color(0x0014_2a20),
                neutral_soft: color(0x00dd_e5dc),
                ink: color(0x001f_3a2d),
                ink_body: color(0x0044_594d),
                ink_muted: color(0x0058_6b61),
                on_ink: color(0x00f7_f5ea),
                border: color(0x00e2_e0cf),
                border_strong: color(0x0073_8679),
                focus: color(0x001f_3a2d),
                accent: color(0x00be_4628),
                accent_strong: color(0x009d_3a21),
                accent_soft: color(0x00f9_e0d8),
                on_accent: color(0x00ff_ffff),
                accent_on_ink: color(0x00f0_876b),
                scrim: rgba(0x0f1f_1866).into(),
                selection: color(0x00f0_bfae),
                on_selection: color(0x001f_3a2d),
                success: color(0x0017_6b61),
                success_soft: color(0x00e2_f3ef),
                warning: color(0x0096_500f),
                warning_soft: color(0x00fb_ead3),
                danger: color(0x00b8_1f1f),
                danger_soft: color(0x00fb_e3e1),
                logo_tile: color(0x001f_3a2d),
                logo_glyph: color(0x00f7_f5ea),
                logo_dot: color(0x00e0_694a),
                logo_dot_on_ink: color(0x00e0_694a),
                shadow_sm: Shadow::new(0x1f3a_2d14, 1.0, 3.0),
                shadow_md: Shadow::new(0x1f3a_2d1a, 4.0, 12.0),
                shadow_lg: Shadow::new(0x1f3a_2d1f, 8.0, 24.0),
                shadow_xl: Shadow::new(0x1f3a_2d29, 16.0, 48.0),
                shadow_accent: Shadow::new(0xc249_2b59, 4.0, 16.0),
                shadow_inset: Shadow::new(0x1f3a_2d0f, 1.0, 2.0).inside(),
            },
            dark: Scheme {
                bg: color(0x000f_1f18),
                surface: color(0x0018_3026),
                surface_sunken: color(0x000a_1611),
                surface_hover: color(0x000f_1f18),
                surface_ink: color(0x0023_4235),
                surface_ink_hover: color(0x002d_5243),
                neutral_soft: color(0x0023_4235),
                ink: color(0x00f7_f5ea),
                ink_body: color(0x00d3_d8cc),
                ink_muted: color(0x009d_b0a4),
                on_ink: color(0x00f7_f5ea),
                border: color(0x0023_4235),
                border_strong: color(0x006f_8a7c),
                focus: color(0x00f7_f5ea),
                accent: color(0x00f0_876b),
                accent_strong: color(0x00f4_a38c),
                accent_soft: color(0x004a_2014),
                on_accent: color(0x0026_0c04),
                accent_on_ink: color(0x00f4_a38c),
                scrim: rgba(0x0000_008c).into(),
                selection: color(0x008a_3a24),
                on_selection: color(0x00f7_f5ea),
                success: color(0x005c_c4b3),
                success_soft: color(0x000d_3a36),
                warning: color(0x00e8_a55a),
                warning_soft: color(0x003f_2a0f),
                danger: color(0x00f5_8079),
                danger_soft: color(0x004a_1a1c),
                logo_tile: color(0x00f7_f5ea),
                logo_glyph: color(0x001f_3a2d),
                logo_dot: color(0x00be_4628),
                logo_dot_on_ink: color(0x00f0_876b),
                shadow_sm: Shadow::new(0x0000_0066, 1.0, 3.0),
                shadow_md: Shadow::new(0x0000_0073, 4.0, 12.0),
                shadow_lg: Shadow::new(0x0000_0080, 8.0, 24.0),
                shadow_xl: Shadow::new(0x0000_008c, 16.0, 48.0),
                shadow_accent: Shadow::new(0xf087_6b40, 4.0, 16.0),
                shadow_inset: Shadow::new(0x0000_004d, 1.0, 2.0).inside(),
            },
        }
    }

    /// The variant for `appearance`; vibrant appearances read as their plain ones.
    #[must_use]
    pub const fn scheme(&self, appearance: WindowAppearance) -> Scheme {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => self.light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => self.dark,
        }
    }

    /// Chooses Matcha unless a theme is already chosen, and makes the chosen
    /// theme's schemes gpui-component's light and dark themes, applying the
    /// one for its current mode, so its widgets wear Loaf's colours.
    pub fn register(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::matcha());
        }
        let theme = *cx.global::<Self>();
        let light = Rc::new(theme.config(ThemeMode::Light, cx));
        let dark = Rc::new(theme.config(ThemeMode::Dark, cx));
        gpui_component::Theme::update(cx, |stock| {
            stock.light_theme = light;
            stock.dark_theme = dark;
        });
        let mode = gpui_component::Theme::global(cx).mode;
        gpui_component::Theme::change(mode, None, cx);
        Self::wear_selection(cx);
        Self::wear_list_fills(cx);
    }

    /// Wears the chosen theme's variant for `appearance`: the current
    /// [`Scheme`], and its registered gpui-component theme.
    pub fn apply(appearance: WindowAppearance, cx: &mut App) {
        gpui_component::Theme::change(appearance, None, cx);
        Self::wear_selection(cx);
        Self::wear_list_fills(cx);
        let scheme = cx.global::<Self>().scheme(appearance);
        cx.set_global(scheme);
    }

    /// Sets gpui-component's selection to the scheme's opaque `selection`.
    /// gpui-component caps a theme's selection at 30% opacity; its inputs
    /// paint the selection under the text, so the full colour reads as the
    /// design system draws it.
    fn wear_selection(cx: &mut App) {
        let theme = *cx.global::<Self>();
        let stock = gpui_component::Theme::global_mut(cx);
        let scheme = if stock.mode.is_dark() { theme.dark } else { theme.light };
        stock.colors.selection = scheme.selection;
    }

    /// Gives gpui-component's list items the design system's List row
    /// fills, in the scheme's exact colours: `surface-sunken` on hover and
    /// `neutral-soft` when selected. With the active highlight off a
    /// selected item fills with the accent; the active highlight's own fill
    /// is capped at 20% opacity.
    fn wear_list_fills(cx: &mut App) {
        let theme = *cx.global::<Self>();
        let stock = gpui_component::Theme::global_mut(cx);
        let scheme = if stock.mode.is_dark() { theme.dark } else { theme.light };
        stock.list.active_highlight = false;
        stock.colors.accent = scheme.neutral_soft;
        stock.colors.list_hover = scheme.surface_sunken;
        stock.tokens.list_hover = scheme.surface_sunken.into();
    }

    /// This theme's variant for `mode` as a gpui-component theme, with
    /// gpui-component's own syntax colours for code.
    fn config(&self, mode: ThemeMode, cx: &App) -> ThemeConfig {
        let registry = ThemeRegistry::global(cx);
        let (scheme, variant, stock) = if mode.is_dark() {
            (self.dark, "dark", registry.default_dark_theme())
        } else {
            (self.light, "light", registry.default_light_theme())
        };
        let mut config = ThemeConfig::default();
        config.name = SharedString::from(format!("Loaf {} {variant}", self.name));
        config.mode = mode;
        config.font_family = Some(fonts::BODY.into());
        config.mono_font_family = Some(fonts::MONO.into());
        config.highlight.clone_from(&stock.highlight);
        config.colors = ThemeConfigColors::from(&scheme);
        config
    }
}

impl From<&Scheme> for ThemeConfigColors {
    /// The colours Loaf has tokens for. gpui-component derives the rest
    /// (lists from the background, hover shades by blending) when it applies
    /// the theme.
    fn from(scheme: &Scheme) -> Self {
        // ponytail: `to_hex` truncates, so a colour can land one step in 255
        // below Loaf's; round instead if anyone ever sees it.
        let hex = |color: Hsla| Some(SharedString::from(color.to_hex()));
        let mut colors = Self::default();
        // Grounds and text.
        colors.background = hex(scheme.bg);
        colors.foreground = hex(scheme.ink);
        colors.muted = hex(scheme.surface_sunken);
        colors.muted_foreground = hex(scheme.ink_muted);
        colors.popover = hex(scheme.surface);
        colors.popover_foreground = hex(scheme.ink);
        colors.title_bar = hex(scheme.bg);
        colors.title_bar_border = hex(scheme.border);
        colors.window_border = hex(scheme.border_strong);
        colors.border = hex(scheme.border);
        colors.input = hex(scheme.border_strong);
        // Focus, selection, the caret and links.
        colors.ring = hex(scheme.focus);
        colors.caret = hex(scheme.accent);
        colors.selection = hex(scheme.selection);
        colors.link = hex(scheme.accent);
        // Hover fills on menu items; a selected list item's fill.
        colors.accent = hex(scheme.neutral_soft);
        colors.list_hover = hex(scheme.surface_sunken);
        colors.accent_foreground = hex(scheme.ink);
        colors.primary = hex(scheme.accent);
        colors.primary_foreground = hex(scheme.on_accent);
        colors.danger = hex(scheme.danger);
        colors.danger_foreground = hex(scheme.on_accent);
        // Quiet controls: the Linux window buttons.
        colors.secondary = hex(scheme.surface);
        colors.secondary_foreground = hex(scheme.ink);
        colors.scrollbar_thumb = hex(scheme.border_strong);
        colors
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Hsla, Pixels, Rgba, TestAppContext, WindowAppearance, px};
    use serde_json::Value;

    use super::*;

    /// The design system's tokens, as vendored.
    fn tokens() -> Value {
        serde_json::from_str(include_str!("../../design/tokens.json")).unwrap()
    }

    /// `#rrggbb`, or `rgba(r, g, b, a)` with its alpha to the nearest step
    /// in 255, as a colour.
    #[expect(clippy::float_arithmetic, reason = "CSS channels are out of 255")]
    fn hex(text: &str) -> Hsla {
        let Some(parts) = text.strip_prefix("rgba(").and_then(|rest| rest.strip_suffix(')')) else {
            return Rgba::try_from(text).unwrap().into();
        };
        let parts: Vec<f32> = parts.split(',').map(|part| part.trim().parse().unwrap()).collect();
        let alpha = (parts[3] * 255.0).round();
        Rgba {
            r: parts[0] / 255.0,
            g: parts[1] / 255.0,
            b: parts[2] / 255.0,
            a: alpha / 255.0,
        }
        .into()
    }

    /// `color` as it comes out of a gpui-component theme config.
    fn through_config(color: Hsla) -> Hsla {
        hex(&color.to_hex())
    }

    /// `12px` or `0.45` as a number.
    fn number(text: &str) -> f32 {
        text.trim_end_matches("px").parse().unwrap()
    }

    /// The scheme field a colour token names; a token with no field fails by name.
    fn colour(scheme: &Scheme, name: &str) -> Hsla {
        match name {
            "bg" => scheme.bg,
            "surface" => scheme.surface,
            "surface-sunken" => scheme.surface_sunken,
            "surface-hover" => scheme.surface_hover,
            "surface-ink" => scheme.surface_ink,
            "surface-ink-hover" => scheme.surface_ink_hover,
            "neutral-soft" => scheme.neutral_soft,
            "ink" => scheme.ink,
            "ink-body" => scheme.ink_body,
            "ink-muted" => scheme.ink_muted,
            "on-ink" => scheme.on_ink,
            "border" => scheme.border,
            "border-strong" => scheme.border_strong,
            "focus" => scheme.focus,
            "accent" => scheme.accent,
            "accent-strong" => scheme.accent_strong,
            "accent-soft" => scheme.accent_soft,
            "on-accent" => scheme.on_accent,
            "accent-on-ink" => scheme.accent_on_ink,
            "scrim" => scheme.scrim,
            "selection" => scheme.selection,
            "on-selection" => scheme.on_selection,
            "success" => scheme.success,
            "success-soft" => scheme.success_soft,
            "warning" => scheme.warning,
            "warning-soft" => scheme.warning_soft,
            "danger" => scheme.danger,
            "danger-soft" => scheme.danger_soft,
            "logo-tile" => scheme.logo_tile,
            "logo-glyph" => scheme.logo_glyph,
            "logo-dot" => scheme.logo_dot,
            "logo-dot-on-ink" => scheme.logo_dot_on_ink,
            other => panic!("no scheme field for colour token {other}"),
        }
    }

    /// The scheme field a shadow token names.
    fn shadow(scheme: &Scheme, name: &str) -> Shadow {
        match name {
            "shadow-sm" => scheme.shadow_sm,
            "shadow-md" => scheme.shadow_md,
            "shadow-lg" => scheme.shadow_lg,
            "shadow-xl" => scheme.shadow_xl,
            "shadow-accent" => scheme.shadow_accent,
            "shadow-inset" => scheme.shadow_inset,
            other => panic!("no scheme field for shadow token {other}"),
        }
    }

    /// The constant a spacing, radius or size token names.
    fn length(name: &str) -> Pixels {
        match name {
            "space-1" => SPACE_1,
            "space-2" => SPACE_2,
            "space-3" => SPACE_3,
            "space-4" => SPACE_4,
            "space-5" => SPACE_5,
            "space-6" => SPACE_6,
            "space-8" => SPACE_8,
            "space-10" => SPACE_10,
            "space-12" => SPACE_12,
            "space-16" => SPACE_16,
            "space-20" => SPACE_20,
            "space-24" => SPACE_24,
            "radius-sm" => RADIUS_SM,
            "radius-md" => RADIUS_MD,
            "radius-lg" => RADIUS_LG,
            "radius-xl" => RADIUS_XL,
            "radius-2xl" => RADIUS_2XL,
            "radius-3xl" => RADIUS_3XL,
            "radius-full" => RADIUS_FULL,
            "control-sm" => CONTROL_SM,
            "control-md" => CONTROL_MD,
            "control-lg" => CONTROL_LG,
            "touch-min" => TOUCH_MIN,
            "icon-sm" => ICON_SM,
            "icon-md" => ICON_MD,
            "icon-lg" => ICON_LG,
            "line-hairline" => LINE_HAIRLINE,
            "line-control" => LINE_CONTROL,
            "line-focus" => LINE_FOCUS,
            other => panic!("no constant for token {other}"),
        }
    }

    #[expect(clippy::float_arithmetic, reason = "alpha is compared within one step in 255")]
    /// Asserts `actual` matches a CSS shadow such as `inset 0 1px 2px rgba(31,58,45,0.06)`,
    /// within one step in 255 for the alpha.
    fn assert_shadow(actual: Shadow, css: &str, what: &str) {
        let inset = css.starts_with("inset ");
        let css = css.trim_start_matches("inset ");
        let (lengths, colour) = css.split_once(" rgba(").unwrap();
        let lengths: Vec<f32> = lengths.split(' ').map(number).collect();
        let parts: Vec<f32> = colour
            .trim_end_matches(')')
            .split(',')
            .map(|part| part.trim().parse().unwrap())
            .collect();
        let rgba: Rgba = actual.color.into();
        assert_eq!(actual.inset, inset, "{what}");
        assert_eq!(lengths[0], 0.0, "{what}: x offset");
        assert_eq!(actual.y, px(lengths[1]), "{what}");
        assert_eq!(actual.blur, px(lengths[2]), "{what}");
        for (got, want) in [
            (rgba.r, parts[0] / 255.0),
            (rgba.g, parts[1] / 255.0),
            (rgba.b, parts[2] / 255.0),
            (rgba.a, parts[3]),
        ] {
            assert!((got - want).abs() <= 1.0 / 255.0 + 1e-4, "{what}: {got} != {want}");
        }
    }

    #[test]
    #[expect(clippy::float_cmp_const, reason = "token values are exact decimals")]
    fn tokens_match_the_design_system() {
        let tokens = tokens();
        let matcha = Theme::matcha();
        for token in tokens["color"]["tokens"].as_array().unwrap() {
            let name = token["name"].as_str().unwrap();
            if ["forest-", "terracotta-", "cream-"]
                .iter()
                .any(|ramp| name.starts_with(ramp))
            {
                continue;
            }
            assert_eq!(
                colour(&matcha.light, name),
                hex(token["value"]["light"].as_str().unwrap()),
                "{name} light"
            );
            assert_eq!(
                colour(&matcha.dark, name),
                hex(token["value"]["dark"].as_str().unwrap()),
                "{name} dark"
            );
        }
        for token in tokens["shadow"]["tokens"].as_array().unwrap() {
            let name = token["name"].as_str().unwrap();
            assert_shadow(
                shadow(&matcha.light, name),
                token["value"]["light"].as_str().unwrap(),
                name,
            );
            assert_shadow(
                shadow(&matcha.dark, name),
                token["value"]["dark"].as_str().unwrap(),
                name,
            );
        }
        for group in ["spacing", "radius", "size"] {
            for token in tokens[group]["tokens"].as_array().unwrap() {
                let name = token["name"].as_str().unwrap();
                assert_eq!(length(name), px(number(token["value"].as_str().unwrap())), "{name}");
            }
        }
        let disabled = &tokens["opacity"]["tokens"][0];
        assert_eq!(disabled["name"], "opacity-disabled");
        assert_eq!(OPACITY_DISABLED, number(disabled["value"].as_str().unwrap()));
    }

    #[test]
    fn a_theme_picks_its_variant_for_the_appearance() {
        let matcha = Theme::matcha();
        assert_eq!(matcha.scheme(WindowAppearance::Light), matcha.light);
        assert_eq!(matcha.scheme(WindowAppearance::VibrantLight), matcha.light);
        assert_eq!(matcha.scheme(WindowAppearance::Dark), matcha.dark);
        assert_eq!(matcha.scheme(WindowAppearance::VibrantDark), matcha.dark);
    }

    #[gpui::test]
    fn registering_applies_the_chosen_theme_at_once(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            Theme::register(cx);
            let colors = gpui_component::Theme::global(cx).colors;
            assert_eq!(colors.background, through_config(Theme::matcha().light.bg));
        });
    }

    #[gpui::test]
    fn gpui_component_themes_are_named_for_the_theme(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            Theme::register(cx);
            let theme = gpui_component::Theme::global(cx);
            assert_eq!(theme.light_theme.name.as_ref(), "Loaf Matcha light");
            assert_eq!(theme.dark_theme.name.as_ref(), "Loaf Matcha dark");
        });
    }

    #[gpui::test]
    fn list_items_wear_the_list_rows_fills(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            Theme::register(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                Theme::apply(appearance, cx);
                let scheme = *cx.global::<Scheme>();
                let theme = gpui_component::Theme::global(cx);
                // A selected item fills with the accent when the active
                // highlight is off.
                assert!(!theme.list.active_highlight, "{appearance:?}");
                assert_eq!(theme.colors.accent, scheme.neutral_soft, "{appearance:?}");
                assert_eq!(theme.tokens.list_hover.color, scheme.surface_sunken, "{appearance:?}");
            }
        });
    }

    #[gpui::test]
    fn gpui_component_draws_in_loafs_fonts(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            Theme::register(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                Theme::apply(appearance, cx);
                let theme = gpui_component::Theme::global(cx);
                assert_eq!(theme.font_family.as_ref(), fonts::BODY, "{appearance:?}");
                assert_eq!(theme.mono_font_family.as_ref(), fonts::MONO, "{appearance:?}");
            }
        });
    }

    #[gpui::test]
    fn gpui_component_wears_the_scheme_for_the_appearance(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            Theme::register(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                Theme::apply(appearance, cx);
                let scheme = *cx.global::<Scheme>();
                assert_eq!(scheme, Theme::matcha().scheme(appearance), "{appearance:?}");
                let theme = gpui_component::Theme::global(cx);
                let colors = theme.colors;
                assert_eq!(colors.background, through_config(scheme.bg), "{appearance:?}");
                assert_eq!(colors.selection, scheme.selection, "{appearance:?}");
                assert_eq!(colors.caret, through_config(scheme.accent), "{appearance:?}");
                assert_eq!(colors.ring, through_config(scheme.focus), "{appearance:?}");
                // Derived by gpui-component from the background.
                assert_eq!(colors.list, through_config(scheme.bg), "{appearance:?}");
                assert_eq!(theme.highlight_theme.appearance, theme.mode, "{appearance:?}");
            }
        });
    }
}
