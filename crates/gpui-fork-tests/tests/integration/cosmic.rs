//! The fork's Linux text system: an emoji font the app embeds is kept as a
//! fallback, draws whole sequences, and replaces an earlier font of its name.

use alloc::borrow::Cow;

use gpui::{PlatformTextSystem as _, font};
use gpui_wgpu::CosmicTextSystem;

use crate::support::{
    EMOJI_STARTS, Glyph, LINE, LINE_EDGES, LINE_WITH_AN_UNKNOWN_EMOJI, NOTO_BITMAPS, NOTO_FAMILY, NOTO_VECTORS, OUTFIT,
    OUTFIT_FAMILY, TAG_FLAG, UNKNOWN_SEQUENCE, emoji, has_colour, lay_out, lay_out_line, lay_out_text, letters, noto,
    outfit_falling_back_to, rasterise, reachable_offsets, starts,
};

/// A text system holding the machine's fonts, then Outfit and Noto.
fn text_system() -> CosmicTextSystem {
    let text_system = CosmicTextSystem::new(OUTFIT_FAMILY);
    text_system
        .add_fonts(vec![Cow::Borrowed(OUTFIT), Cow::Borrowed(NOTO_BITMAPS)])
        .unwrap();
    text_system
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
    assert!(letters.iter().all(|glyph| glyph.font != noto), "{letters:?}");
}

#[test]
fn a_character_neither_font_has_stays_out_of_the_emoji_font() {
    let text_system = text_system();
    let noto = noto(&text_system);

    let glyphs = lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY));

    let cyrillic: Vec<&Glyph> = glyphs.iter().filter(|glyph| glyph.start >= 50).collect();
    assert!(
        !cyrillic.is_empty() && cyrillic.iter().all(|glyph| glyph.font != noto),
        "{glyphs:?}"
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

#[test]
fn an_emoji_the_font_lacks_leaves_its_neighbours_in_the_font() {
    let text_system = text_system();
    let noto = noto(&text_system);

    let glyphs = lay_out_text(
        &text_system,
        &outfit_falling_back_to(NOTO_FAMILY),
        LINE_WITH_AN_UNKNOWN_EMOJI,
    );

    let faces: Vec<Glyph> = glyphs.iter().copied().filter(|glyph| glyph.font == noto).collect();
    assert_eq!(starts(&faces), [0, 8]);
    assert!(faces.iter().all(|glyph| glyph.is_emoji), "{faces:?}");
}

#[test]
fn a_sequence_the_font_lacks_is_drawn_as_its_parts() {
    let text_system = text_system();
    let noto = noto(&text_system);

    let glyphs = lay_out_text(&text_system, &outfit_falling_back_to(NOTO_FAMILY), UNKNOWN_SEQUENCE);

    let parts = emoji(&glyphs);
    // cosmic-text gives both parts the offset of the cluster they share.
    assert_eq!(starts(&parts), [0, 0]);
    assert!(parts.iter().all(|glyph| glyph.font == noto), "{parts:?}");
}

#[test]
fn a_flag_made_of_tags_is_one_glyph_of_the_font() {
    let text_system = text_system();
    let noto = noto(&text_system);

    let glyphs = lay_out_text(&text_system, &outfit_falling_back_to(NOTO_FAMILY), TAG_FLAG);

    assert_eq!(starts(&emoji(&glyphs)), [0]);
    assert!(glyphs.iter().all(|glyph| glyph.font == noto), "{glyphs:?}");
}

#[test]
fn the_pointer_reaches_only_the_edges_of_whole_emoji() {
    let text_system = text_system();

    let layout = lay_out_line(&text_system, &outfit_falling_back_to(NOTO_FAMILY), LINE);

    assert_eq!(reachable_offsets(&layout), LINE_EDGES);
}
