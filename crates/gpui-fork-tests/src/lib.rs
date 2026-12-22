//! What the tests of Loaf's GPUI fork (`vendor/`) share: the fonts the
//! desktop app embeds, a line that mixes letters with emoji, and a reading
//! of how a text system laid that line out.

use gpui::{FontId, GlyphId, LineLayout};

/// The interface family, which has no emoji.
pub const OUTFIT: &[u8] = include_bytes!("../../loaf-desktop/assets/fonts/Outfit[wght].ttf");
/// Noto Color Emoji as vectors, which Core Text draws.
#[expect(clippy::large_include_file, reason = "the font the app embeds, whole")]
pub const NOTO_VECTORS: &[u8] = include_bytes!("../../loaf-desktop/assets/fonts/Noto-COLRv1.ttf");
/// Noto Color Emoji as bitmaps, which swash draws.
#[expect(clippy::large_include_file, reason = "the font the app embeds, whole")]
pub const NOTO_BITMAPS: &[u8] = include_bytes!("../../loaf-desktop/assets/fonts/NotoColorEmoji.ttf");

/// The interface family's name.
pub const OUTFIT_FAMILY: &str = "Outfit";
/// Both Noto files' family name.
pub const NOTO_FAMILY: &str = "Noto Color Emoji";

/// A letter, six emoji (a face, a family joined by ZWJ, a skin-toned thumb,
/// a flag, a keycap, a text-style smiley), a letter, then a Cyrillic letter
/// neither font has.
pub const LINE: &str = "a😀👨\u{200d}👩\u{200d}👧👍🏽🇯🇵1\u{fe0f}\u{20e3}☺bЖ";

/// The byte offset in [`LINE`] at which each of its six emoji starts.
pub const EMOJI_STARTS: [usize; 6] = [1, 5, 23, 31, 39, 46];

/// One glyph of a laid-out line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    /// The font that draws it.
    pub font: FontId,
    /// Which of the font's glyphs it is.
    pub id: GlyphId,
    /// The byte offset of the text it draws.
    pub start: usize,
    /// Whether the text system paints it in the font's own colours.
    pub is_emoji: bool,
}

/// Every glyph of `layout`, in the order it is drawn.
#[must_use]
pub fn glyphs(layout: &LineLayout) -> Vec<Glyph> {
    layout
        .runs
        .iter()
        .flat_map(|run| {
            run.glyphs.iter().map(|glyph| Glyph {
                font: run.font_id,
                id: glyph.id,
                start: glyph.index,
                is_emoji: glyph.is_emoji,
            })
        })
        .collect()
}

/// Whether `pixels`, four bytes each, hold a pixel that is neither clear
/// nor a shade of grey.
#[must_use]
pub fn has_colour(pixels: &[u8]) -> bool {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|&[first, second, third, alpha]| alpha > 0 && (first != second || second != third))
}

/// The glyphs of `glyphs` that draw [`LINE`]'s emoji.
#[must_use]
pub fn emoji(glyphs: &[Glyph]) -> Vec<Glyph> {
    glyphs.iter().copied().filter(|glyph| glyph.is_emoji).collect()
}

/// The glyphs of `glyphs` that draw [`LINE`]'s two Latin letters.
#[must_use]
pub fn letters(glyphs: &[Glyph]) -> Vec<Glyph> {
    glyphs
        .iter()
        .copied()
        .filter(|glyph| [0, 49].contains(&glyph.start))
        .collect()
}

/// The byte offset at which each of `glyphs` starts.
#[must_use]
pub fn starts(glyphs: &[Glyph]) -> Vec<usize> {
    glyphs.iter().map(|glyph| glyph.start).collect()
}
