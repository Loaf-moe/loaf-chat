//! The fork's Linux text system: an emoji font the app embeds is kept as a
//! fallback, draws whole sequences, and replaces an earlier font of its name;
//! a variable font is drawn at the weight asked for; the system UI font is
//! the machine's; and text is antialiased, in its subpixel order, and
//! hinted as fontconfig says.

use alloc::borrow::Cow;
#[cfg(target_os = "linux")]
use core::hash::{Hash as _, Hasher as _};
#[cfg(target_os = "linux")]
use std::{env, fs, hash::DefaultHasher, path::Path, process::Command};

use gpui::{Font, FontWeight, PlatformTextSystem as _, font};
#[cfg(target_os = "linux")]
use gpui::{TextRenderingMode, px};
use gpui_wgpu::CosmicTextSystem;

use crate::support::{
    EMOJI_STARTS, Glyph, IBM_PLEX_MONO, IBM_PLEX_MONO_FAMILY, LINE, LINE_EDGES, LINE_WITH_AN_UNKNOWN_EMOJI, LORA,
    LORA_FAMILY, NOTO_BITMAPS, NOTO_FAMILY, NOTO_VECTORS, OUTFIT, OUTFIT_FAMILY, TAG_FLAG, UNKNOWN_SEQUENCE, emoji,
    has_colour, ink, lay_out, lay_out_line, lay_out_text, letters, noto, outfit_at, outfit_falling_back_to, rasterise,
    reachable_offsets, starts,
};
#[cfg(target_os = "linux")]
use crate::support::{glyphs, rasterise_as};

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
fn an_emoji_in_bold_text_draws_in_the_embedded_font() {
    let text_system = text_system();
    let noto = noto(&text_system);
    let bold = Font {
        weight: FontWeight::BOLD,
        ..outfit_falling_back_to(NOTO_FAMILY)
    };

    let emoji = emoji(&lay_out(&text_system, &bold));

    assert_eq!(starts(&emoji), EMOJI_STARTS);
    assert!(emoji.iter().all(|glyph| glyph.font == noto), "{emoji:?}");
}

#[test]
fn a_variable_font_draws_more_ink_at_each_heavier_weight() {
    let text_system = text_system();
    let ink_at = |weight| {
        let glyph = *lay_out_text(&text_system, &outfit_at(weight), "a").first().unwrap();
        ink(&rasterise(&text_system, glyph))
    };

    let (thin, regular, bold) = (
        ink_at(FontWeight::THIN),
        ink_at(FontWeight::NORMAL),
        ink_at(FontWeight::BOLD),
    );

    assert!(
        thin < regular && regular < bold,
        "thin {thin}, regular {regular}, bold {bold}"
    );
}

#[test]
fn a_variable_font_is_laid_out_at_the_weight_asked_for() {
    let text_system = text_system();
    let width = |weight| lay_out_line(&text_system, &outfit_at(weight), "mmm").width;

    let (regular, bold) = (width(FontWeight::NORMAL), width(FontWeight::BOLD));

    assert!(regular < bold, "regular {regular:?}, bold {bold:?}");
}

#[test]
fn a_variable_font_asked_for_a_weight_past_its_axis_reports_the_weight_it_draws_at() {
    let text_system = CosmicTextSystem::new_without_system_fonts(LORA_FAMILY);
    text_system.add_fonts(vec![Cow::Borrowed(LORA)]).unwrap();
    let light = Font {
        weight: FontWeight::LIGHT,
        ..font(LORA_FAMILY)
    };

    let font_id = text_system.font_id(&light).unwrap();

    assert_eq!(
        text_system.font_weight_and_style(font_id).unwrap().0,
        FontWeight::NORMAL
    );
}

#[test]
fn a_fallback_with_several_weights_draws_its_weight_nearest_the_text() {
    let text_system = CosmicTextSystem::new_without_system_fonts(OUTFIT_FAMILY);
    let mut fonts = vec![Cow::Borrowed(OUTFIT)];
    fonts.extend(IBM_PLEX_MONO.map(Cow::Borrowed));
    text_system.add_fonts(fonts).unwrap();
    let fallback_weight = |weight| {
        let text = Font {
            weight,
            ..outfit_falling_back_to(IBM_PLEX_MONO_FAMILY)
        };
        let cyrillic = lay_out_text(&text_system, &text, "aЖ")[1];
        text_system.font_weight_and_style(cyrillic.font).unwrap().0
    };

    let drawn = [
        FontWeight::NORMAL,
        FontWeight::MEDIUM,
        FontWeight::SEMIBOLD,
        FontWeight::BOLD,
    ]
    .map(fallback_weight);

    assert_eq!(
        drawn,
        [
            FontWeight::NORMAL,
            FontWeight::MEDIUM,
            FontWeight::SEMIBOLD,
            FontWeight::SEMIBOLD
        ]
    );
}

#[test]
fn a_variable_font_found_by_fallback_is_loaded_once() {
    let text_system = CosmicTextSystem::new_without_system_fonts(OUTFIT_FAMILY);
    text_system
        .add_fonts(vec![Cow::Borrowed(OUTFIT), Cow::Borrowed(LORA)])
        .unwrap();
    let thin = outfit_at(FontWeight::THIN);
    let cyrillic = || lay_out_text(&text_system, &thin, "aЖ")[1].font;

    let (first, second) = (cyrillic(), cyrillic());

    assert_eq!(first, second);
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

#[cfg(target_os = "linux")]
#[test]
fn the_system_ui_font_is_fontconfigs_sans_serif() {
    let fc_match = Command::new("fc-match")
        .args(["--format=%{family[0]}", "sans-serif"])
        .output()
        .unwrap();
    assert!(
        fc_match.status.success(),
        "{}",
        String::from_utf8_lossy(&fc_match.stderr)
    );
    let sans_serif = String::from_utf8(fc_match.stdout).unwrap();
    let text_system = CosmicTextSystem::new("IBM Plex Sans");
    let set = |family: &str| {
        let layout = lay_out_line(&text_system, &font(family), "Hamburgefonstiv 0123");
        let ids: Vec<_> = glyphs(&layout).iter().map(|glyph| glyph.id).collect();
        (layout.width, ids)
    };

    let system_ui = set(".SystemUIFont");

    assert_eq!(system_ui, set(&sans_serif), "{sans_serif:?}");
}

/// What the text system draws "H" in IBM Plex Mono with, under the
/// fontconfig file `FONTCONFIG_FILE` names. Run by `drawn_under`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "run by the fontconfig tests, under a config each writes"]
#[expect(clippy::print_stdout, reason = "prints the line `drawn_under` reads")]
fn drawn_as_fontconfig_says() {
    let text_system = CosmicTextSystem::new(IBM_PLEX_MONO_FAMILY);
    text_system
        .add_fonts(IBM_PLEX_MONO.iter().map(|&file| Cow::Borrowed(file)).collect())
        .unwrap();
    let plex = text_system.font_id(&font(IBM_PLEX_MONO_FAMILY)).unwrap();
    let glyph = lay_out_text(&text_system, &font(IBM_PLEX_MONO_FAMILY), "H")[0];

    let mode = match text_system.recommended_rendering_mode(plex, px(13.0)) {
        TextRenderingMode::PlatformDefault => "PlatformDefault",
        TextRenderingMode::Subpixel => "Subpixel",
        TextRenderingMode::Grayscale => "Grayscale",
    };
    let mask = rasterise_as(&text_system, glyph, mode == "Subpixel");

    let partial = mask
        .iter()
        .filter(|&&coverage| coverage != 0 && coverage != 255)
        .count();
    let mut swapped = mask.clone();
    if mode == "Subpixel" {
        for pixel in swapped.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    let hash = |bytes: &[u8]| {
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        hasher.finish()
    };
    println!(
        "drawn: mode={mode} partial={partial} mask={:x} swapped={:x}",
        hash(&mask),
        hash(&swapped)
    );
}

/// The value of `name=` in a `drawn:` line.
#[cfg(target_os = "linux")]
fn field<'drawn>(drawn: &'drawn str, name: &str) -> &'drawn str {
    drawn
        .split(' ')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
        .unwrap()
}

/// The `drawn:` line `drawn_as_fontconfig_says` prints under a fontconfig
/// file holding only `edits` as a rule for patterns: no system config, no
/// font directories.
#[cfg(target_os = "linux")]
fn drawn_under(name: &str, edits: &str) -> String {
    drawn_under_rule(name, "pattern", edits)
}

/// The `drawn:` line under a fontconfig file holding only `edits` as a rule
/// for `target` ("pattern" or "font").
#[cfg(target_os = "linux")]
fn drawn_under_rule(name: &str, target: &str, edits: &str) -> String {
    let config = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.conf"));
    fs::write(
        &config,
        format!(r#"<?xml version="1.0"?><fontconfig><match target="{target}">{edits}</match></fontconfig>"#),
    )
    .unwrap();
    let child = Command::new(env::current_exe().unwrap())
        .env("FONTCONFIG_FILE", &config)
        .args([
            "cosmic::drawn_as_fontconfig_says",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8(child.stdout).unwrap();
    assert!(
        child.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&child.stderr)
    );
    stdout
        .lines()
        .find_map(|line| line.strip_prefix("drawn: "))
        .unwrap()
        .to_owned()
}

#[cfg(target_os = "linux")]
fn assigned(name: &str, value: &str) -> String {
    format!(r#"<edit name="{name}" mode="assign">{value}</edit>"#)
}

#[cfg(target_os = "linux")]
#[test]
fn a_rule_for_fonts_is_followed_as_one_for_patterns_is() {
    let drawn = drawn_under_rule("font-rgba-rgb", "font", &assigned("rgba", "<const>rgb</const>"));

    assert!(drawn.starts_with("mode=Subpixel "), "{drawn}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_subpixel_rgba_draws_subpixel_text() {
    let drawn = drawn_under("rgba-rgb", &assigned("rgba", "<const>rgb</const>"));

    assert!(drawn.starts_with("mode=Subpixel "), "{drawn}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_bgr_rgba_draws_subpixel_text_in_bgr_order() {
    let rgb = drawn_under("order-rgb", &assigned("rgba", "<const>rgb</const>"));

    let bgr = drawn_under("order-bgr", &assigned("rgba", "<const>bgr</const>"));

    assert_ne!(field(&bgr, "mask"), field(&rgb, "mask"));
    assert_eq!(field(&bgr, "mask"), field(&rgb, "swapped"));
}

#[cfg(target_os = "linux")]
#[test]
fn no_subpixel_rgba_draws_grayscale_text() {
    let drawn = drawn_under("rgba-none", &assigned("rgba", "<const>none</const>"));

    assert!(drawn.starts_with("mode=Grayscale "), "{drawn}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_vertical_rgba_draws_grayscale_text() {
    let drawn = drawn_under("rgba-vrgb", &assigned("rgba", "<const>vrgb</const>"));

    assert!(drawn.starts_with("mode=Grayscale "), "{drawn}");
}

#[cfg(target_os = "linux")]
#[test]
fn hinting_off_draws_the_outline_unhinted() {
    let hinted = drawn_under("hinting-on", &assigned("hinting", "<bool>true</bool>"));

    let unhinted = drawn_under("hinting-off", &assigned("hinting", "<bool>false</bool>"));

    assert_ne!(field(&unhinted, "mask"), field(&hinted, "mask"));
}

#[cfg(target_os = "linux")]
#[test]
fn antialiasing_off_draws_no_partial_pixels() {
    let drawn = drawn_under("antialias-off", &assigned("antialias", "<bool>false</bool>"));

    assert!(drawn.contains(" partial=0 "), "{drawn}");
}
