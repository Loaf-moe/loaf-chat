//! What the tests of both text systems share: the fonts the desktop app
//! embeds, a line that mixes letters with emoji, and a reading of how a text
//! system laid that line out.

use gpui::{
    Font, FontFallbacks, FontId, FontRun, FontWeight, GlyphId, LineLayout, PlatformTextSystem, RenderGlyphParams, font,
    point, px,
};

/// The interface family, which has no emoji.
pub const OUTFIT: &[u8] = include_bytes!("../../../loaf-desktop/assets/fonts/Outfit[wght].ttf");
/// The display family, whose `wght` axis runs from 400 to 700.
pub const LORA: &[u8] = include_bytes!("../../../loaf-desktop/assets/fonts/Lora[wght].ttf");
/// The code family, one file for each of its weights: 400, 500 and 600.
pub const IBM_PLEX_MONO: [&[u8]; 3] = [
    include_bytes!("../../../loaf-desktop/assets/fonts/IBMPlexMono-Regular.ttf"),
    include_bytes!("../../../loaf-desktop/assets/fonts/IBMPlexMono-Medium.ttf"),
    include_bytes!("../../../loaf-desktop/assets/fonts/IBMPlexMono-SemiBold.ttf"),
];
/// Noto Color Emoji as vectors, which Core Text draws.
#[expect(clippy::large_include_file, reason = "the font the app embeds, whole")]
pub const NOTO_VECTORS: &[u8] = include_bytes!("../../../loaf-desktop/assets/fonts/Noto-COLRv1.ttf");
/// Noto Color Emoji as bitmaps, which swash draws.
#[expect(clippy::large_include_file, reason = "the font the app embeds, whole")]
pub const NOTO_BITMAPS: &[u8] = include_bytes!("../../../loaf-desktop/assets/fonts/NotoColorEmoji.ttf");

/// The interface family's name.
pub const OUTFIT_FAMILY: &str = "Outfit";
/// The display family's name.
pub const LORA_FAMILY: &str = "Lora";
/// The code family's name.
pub const IBM_PLEX_MONO_FAMILY: &str = "IBM Plex Mono";
/// Both Noto files' family name.
pub const NOTO_FAMILY: &str = "Noto Color Emoji";

/// A letter, six emoji (a face, a family joined by ZWJ, a skin-toned thumb,
/// a flag, a keycap, a text-style smiley), a letter, then a Cyrillic letter
/// neither font has.
pub const LINE: &str = "a😀👨\u{200d}👩\u{200d}👧👍🏽🇯🇵1\u{fe0f}\u{20e3}☺bЖ";

/// A face, a character no font has (a private-use one, standing for an
/// emoji newer than the font), then a face.
pub const LINE_WITH_AN_UNKNOWN_EMOJI: &str = "😀\u{f0000}😀";

/// A face joined by ZWJ to a loaf: a sequence no font has a glyph for.
pub const UNKNOWN_SEQUENCE: &str = "😀\u{200d}🍞";

/// England's flag: a black flag, five tag characters and a cancel tag.
pub const TAG_FLAG: &str = "🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}";

/// The byte offset in [`LINE`] at which each of its six emoji starts.
pub const EMOJI_STARTS: [usize; 6] = [1, 5, 23, 31, 39, 46];

/// Every byte offset in [`LINE`] at which a letter or a whole emoji starts
/// or ends: where a selection may begin and end.
pub const LINE_EDGES: [usize; 10] = [0, 1, 5, 23, 31, 39, 46, 49, 50, 52];

/// The offsets in a line laid out as `layout` that the pointer can reach,
/// trying every pixel across it.
#[must_use]
pub fn reachable_offsets(layout: &LineLayout) -> Vec<usize> {
    let mut offsets: Vec<usize> = (0_u16..1000)
        .map(|pixel| gpui::px(f32::from(pixel)))
        .take_while(|x| *x <= layout.width)
        .map(|x| layout.closest_index_for_x(x))
        .collect();
    offsets.dedup();
    offsets
}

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

/// The glyphs of `glyphs` the text system marks as emoji.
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

/// Outfit at `weight`.
#[must_use]
pub fn outfit_at(weight: FontWeight) -> Font {
    Font {
        weight,
        ..font(OUTFIT_FAMILY)
    }
}

/// How much of a glyph's mask is painted: its pixels' coverage, summed.
#[must_use]
pub fn ink(mask: &[u8]) -> u64 {
    mask.iter().map(|&coverage| u64::from(coverage)).sum()
}

/// Outfit, falling back to `family`.
#[must_use]
pub fn outfit_falling_back_to(family: &str) -> Font {
    let mut outfit = font(OUTFIT_FAMILY);
    outfit.fallbacks = Some(FontFallbacks::from_fonts(vec![family.to_owned()]));
    outfit
}

/// How `text_system` lays out `text` set in `font`.
pub fn lay_out_line(text_system: &dyn PlatformTextSystem, font: &Font, text: &str) -> LineLayout {
    let font_id = text_system.font_id(font).unwrap();
    text_system.layout_line(
        text,
        px(15.0),
        &[FontRun {
            len: text.len(),
            font_id,
        }],
    )
}

/// The glyphs of `text` set in `font`.
pub fn lay_out_text(text_system: &dyn PlatformTextSystem, font: &Font, text: &str) -> Vec<Glyph> {
    glyphs(&lay_out_line(text_system, font, text))
}

/// The glyphs of [`LINE`] set in `font`.
pub fn lay_out(text_system: &dyn PlatformTextSystem, font: &Font) -> Vec<Glyph> {
    lay_out_text(text_system, font, LINE)
}

/// The font that draws a face when Outfit falls back to Noto: Noto.
pub fn noto(text_system: &dyn PlatformTextSystem) -> FontId {
    emoji(&lay_out(text_system, &outfit_falling_back_to(NOTO_FAMILY)))
        .first()
        .unwrap()
        .font
}

/// The pixels `text_system` paints for `glyph` at 32px on a 2x display.
pub fn rasterise(text_system: &dyn PlatformTextSystem, glyph: Glyph) -> Vec<u8> {
    rasterise_as(text_system, glyph, false)
}

/// The pixels `text_system` paints for `glyph` at 32px on a 2x display, as a
/// subpixel mask (four bytes a pixel) when `subpixel_rendering` is set.
pub fn rasterise_as(text_system: &dyn PlatformTextSystem, glyph: Glyph, subpixel_rendering: bool) -> Vec<u8> {
    let params = RenderGlyphParams {
        font_id: glyph.font,
        glyph_id: glyph.id,
        font_size: px(32.0),
        subpixel_variant: point(0, 0),
        scale_factor: 2.0,
        is_emoji: glyph.is_emoji,
        subpixel_rendering,
        dilation: 0,
    };
    let bounds = text_system.glyph_raster_bounds(&params).unwrap();
    text_system.rasterize_glyph(&params, bounds).unwrap().1
}
