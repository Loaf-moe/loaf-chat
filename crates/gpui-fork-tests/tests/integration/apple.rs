//! The fork's macOS text system: a font the app embeds is a fallback, and a
//! colour font is painted in its colours.

use alloc::borrow::Cow;

use gpui::{PlatformTextSystem as _, font};
use gpui_apple::AppleTextSystem;

use crate::support::{
    EMOJI_STARTS, Glyph, LINE, LINE_EDGES, LINE_WITH_AN_UNKNOWN_EMOJI, NOTO_FAMILY, NOTO_VECTORS, OUTFIT,
    OUTFIT_FAMILY, TAG_FLAG, UNKNOWN_SEQUENCE, emoji, has_colour, lay_out, lay_out_line, lay_out_text, letters, noto,
    outfit_falling_back_to, rasterise, reachable_offsets, starts,
};

/// A text system holding Outfit and Noto.
fn text_system() -> AppleTextSystem {
    let text_system = AppleTextSystem::new();
    text_system
        .add_fonts(vec![Cow::Borrowed(OUTFIT), Cow::Borrowed(NOTO_VECTORS)])
        .unwrap();
    text_system
}

#[test]
fn an_embedded_fallback_draws_the_emoji() {
    let text_system = text_system();
    let by_the_system = emoji(&lay_out(&text_system, &font(OUTFIT_FAMILY)));

    let glyphs = lay_out(&text_system, &outfit_falling_back_to(NOTO_FAMILY));

    let emoji = emoji(&glyphs);
    let noto = emoji.first().unwrap().font;
    // The system draws the text-style smiley, the last of the six, in a plain font.
    assert_eq!(starts(&by_the_system), EMOJI_STARTS[..5]);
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
    // The system draws the text-style smiley, the last of the six, in a plain font.
    assert_eq!(starts(&by_the_system), EMOJI_STARTS[..5]);
    assert!(by_the_system.iter().all(|glyph| glyph.font != face.font), "{face:?}");

    assert!(has_colour(&rasterise(&text_system, face)));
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
    // Core Text gives the joiner between the parts a glyph of its own.
    assert_eq!(starts(&parts), [0, 4, 7]);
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
