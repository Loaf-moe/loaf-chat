//! The fork's Linux text system: an emoji font the app embeds is kept as a
//! fallback, draws whole sequences, and replaces an earlier font of its name.

use alloc::borrow::Cow;

use gpui::{Font, FontFallbacks, FontRun, PlatformTextSystem as _, RenderGlyphParams, font, point, px};
use gpui_fork_tests::{
    EMOJI_STARTS, Glyph, LINE, NOTO_BITMAPS, NOTO_FAMILY, NOTO_VECTORS, OUTFIT, OUTFIT_FAMILY, emoji, glyphs,
    has_colour, letters, starts,
};
use gpui_wgpu::CosmicTextSystem;

/// A text system holding the machine's fonts, then Outfit and Noto.
fn text_system() -> CosmicTextSystem {
    let text_system = CosmicTextSystem::new(OUTFIT_FAMILY);
    text_system
        .add_fonts(vec![Cow::Borrowed(OUTFIT), Cow::Borrowed(NOTO_BITMAPS)])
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
fn lay_out(text_system: &CosmicTextSystem, font: &Font) -> Vec<Glyph> {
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

/// The pixels `text_system` paints for `glyph` at 32px on a 2x display.
fn rasterise(text_system: &CosmicTextSystem, glyph: Glyph) -> Vec<u8> {
    let params = RenderGlyphParams {
        font_id: glyph.font,
        glyph_id: glyph.id,
        font_size: px(32.0),
        subpixel_variant: point(0, 0),
        scale_factor: 2.0,
        is_emoji: glyph.is_emoji,
        subpixel_rendering: false,
        dilation: 0,
    };
    let bounds = text_system.glyph_raster_bounds(&params).unwrap();
    text_system.rasterize_glyph(&params, bounds).unwrap().1
}

#[test]
fn an_embedded_fallback_draws_the_emoji() {
    let text_system = text_system();

    let glyphs = lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY));

    let emoji = emoji(&glyphs);
    let noto = emoji.first().unwrap().font;
    assert_eq!(starts(&emoji), EMOJI_STARTS);
    assert!(emoji.iter().all(|glyph| glyph.font == noto), "{emoji:?}");
    let letters = letters(&glyphs);
    assert_eq!(starts(&letters), [0, 49]);
    assert!(
        letters.iter().all(|glyph| glyph.font != noto && !glyph.is_emoji),
        "{letters:?}"
    );
}

#[test]
fn a_character_neither_font_has_is_not_an_emoji() {
    let text_system = text_system();

    let glyphs = lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY));

    assert!(
        glyphs
            .iter()
            .filter(|glyph| glyph.start >= 50)
            .all(|glyph| !glyph.is_emoji)
    );
}

#[test]
fn an_emoji_rasterises_in_colour() {
    let text_system = text_system();
    let face = *emoji(&lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY)))
        .first()
        .unwrap();

    assert!(has_colour(&rasterise(&text_system, face)));
}

#[test]
fn a_missing_fallback_family_leaves_the_primary_font() {
    let text_system = text_system();
    let alone = lay_out(&text_system, &font(OUTFIT_FAMILY));

    let glyphs = lay_out(&text_system, &outfit_falling_back_to("No Such Family"));

    assert_eq!(
        letters(&glyphs).iter().map(|glyph| glyph.id).collect::<Vec<_>>(),
        letters(&alone).iter().map(|glyph| glyph.id).collect::<Vec<_>>()
    );
}

#[test]
fn an_emoji_font_is_refused_as_a_primary_font() {
    let text_system = text_system();
    drop(lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY)));

    text_system.font_id(&font(NOTO_FAMILY)).unwrap_err();
}

#[test]
fn fonts_added_later_replace_a_family_of_the_same_name() {
    let text_system = CosmicTextSystem::new_without_system_fonts(OUTFIT_FAMILY);
    text_system.add_fonts(vec![Cow::Borrowed(NOTO_VECTORS)]).unwrap();
    text_system
        .add_fonts(vec![Cow::Borrowed(OUTFIT), Cow::Borrowed(NOTO_BITMAPS)])
        .unwrap();

    let face = *emoji(&lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY)))
        .first()
        .unwrap();

    // swash paints the bitmap file's glyphs in colour and has no painter
    // for the vector file's.
    assert!(has_colour(&rasterise(&text_system, face)));
}
