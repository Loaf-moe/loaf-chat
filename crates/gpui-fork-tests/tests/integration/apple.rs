//! The fork's macOS text system: a font the app embeds is a fallback, and a
//! colour font is painted in its colours.

use alloc::borrow::Cow;

use gpui::{Font, FontFallbacks, FontRun, PlatformTextSystem as _, RenderGlyphParams, font, point, px};
use gpui_apple::AppleTextSystem;
use gpui_fork_tests::{
    EMOJI_STARTS, Glyph, LINE, NOTO_FAMILY, NOTO_VECTORS, OUTFIT, OUTFIT_FAMILY, emoji, glyphs, has_colour, letters,
    starts,
};

/// A text system holding Outfit and Noto.
fn text_system() -> AppleTextSystem {
    let text_system = AppleTextSystem::new();
    text_system
        .add_fonts(vec![Cow::Borrowed(OUTFIT), Cow::Borrowed(NOTO_VECTORS)])
        .unwrap();
    text_system
}

/// Outfit, falling back to `family`.
fn outfit_falling_back_to(family: &str) -> Font {
    let mut outfit = font(OUTFIT_FAMILY);
    outfit.fallbacks = Some(FontFallbacks::from_fonts(vec![family.to_owned()]));
    outfit
}

/// The glyphs of [`LINE`] set in `font`.
fn lay_out(text_system: &AppleTextSystem, font: &Font) -> Vec<Glyph> {
    let font_id = text_system.font_id(font).unwrap();
    glyphs(&text_system.layout_line(
        LINE,
        px(15.0),
        &[FontRun {
            len: LINE.len(),
            font_id,
        }],
    ))
}

#[test]
fn an_embedded_fallback_draws_the_emoji() {
    let text_system = text_system();
    let by_the_system = emoji(&lay_out(&text_system, &font(OUTFIT_FAMILY)));

    let glyphs = lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY));

    let emoji = emoji(&glyphs);
    let noto = emoji.first().unwrap().font;
    assert_eq!(starts(&emoji), EMOJI_STARTS);
    assert!(emoji.iter().all(|glyph| glyph.font == noto), "{emoji:?}");
    assert!(
        by_the_system.iter().all(|glyph| glyph.font != noto),
        "{by_the_system:?}"
    );
    let letters = letters(&glyphs);
    assert_eq!(starts(&letters), [0, 49]);
    assert!(letters.iter().all(|glyph| glyph.font != noto), "{letters:?}");
}

#[test]
fn a_character_neither_font_has_gets_a_system_font() {
    let text_system = text_system();

    let glyphs = lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY));

    let cyrillic = glyphs.iter().find(|glyph| glyph.start == 50).unwrap();
    let taken: Vec<_> = glyphs
        .iter()
        .filter(|glyph| glyph.start < 50)
        .map(|glyph| glyph.font)
        .collect();
    assert!(!cyrillic.is_emoji && !taken.contains(&cyrillic.font), "{cyrillic:?}");
}

#[test]
fn an_emoji_rasterises_in_colour() {
    let text_system = text_system();
    let by_the_system = emoji(&lay_out(&text_system, &font(OUTFIT_FAMILY)));
    let face = *emoji(&lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY)))
        .first()
        .unwrap();
    assert!(by_the_system.iter().all(|glyph| glyph.font != face.font), "{face:?}");
    let params = RenderGlyphParams {
        font_id: face.font,
        glyph_id: face.id,
        font_size: px(32.0),
        subpixel_variant: point(0, 0),
        scale_factor: 2.0,
        is_emoji: face.is_emoji,
        subpixel_rendering: false,
        dilation: 0,
    };

    let bounds = text_system.glyph_raster_bounds(&params).unwrap();
    let (_, pixels) = text_system.rasterize_glyph(&params, bounds).unwrap();

    assert!(has_colour(&pixels));
}

#[test]
fn a_missing_fallback_family_leaves_the_primary_font() {
    let text_system = text_system();
    let alone = lay_out(&text_system, &font(OUTFIT_FAMILY));

    let glyphs = lay_out(&text_system, &outfit_falling_back_to("No Such Family"));

    assert_eq!(starts(&glyphs), starts(&alone));
    assert_eq!(
        letters(&glyphs).iter().map(|glyph| glyph.id).collect::<Vec<_>>(),
        letters(&alone).iter().map(|glyph| glyph.id).collect::<Vec<_>>()
    );
}
