//! Lora, Outfit, IBM Plex Mono and Noto Color Emoji, embedded in the binary.

use alloc::borrow::Cow;
use std::sync::LazyLock;

use gpui::{App, FontFallbacks};

/// Headings and the brand line.
pub const DISPLAY: &str = "Lora";
/// Everything in the interface.
pub const BODY: &str = "Outfit";
/// Small uppercase labels.
pub const MONO: &str = "IBM Plex Mono";
/// People's emoji, in every other family's text.
#[cfg(not(target_os = "windows"))]
pub const EMOJI: &str = "Noto Color Emoji";
/// People's emoji, in every other family's text: the family Windows ships.
#[cfg(target_os = "windows")]
pub const EMOJI: &str = "Segoe UI Emoji";

/// The font files, in the order the text system reads them.
const FILES: [&[u8]; 7] = [
    include_bytes!("../../assets/fonts/Lora[wght].ttf"),
    include_bytes!("../../assets/fonts/Lora-Italic[wght].ttf"),
    include_bytes!("../../assets/fonts/Outfit[wght].ttf"),
    include_bytes!("../../assets/fonts/IBMPlexMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/IBMPlexMono-Medium.ttf"),
    include_bytes!("../../assets/fonts/IBMPlexMono-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/IBMPlexMono-Italic.ttf"),
];

/// Noto Color Emoji as vectors, the form Core Text draws.
#[cfg(target_os = "macos")]
#[expect(clippy::large_include_file, reason = "every emoji is in the one file")]
const EMOJI_FILE: &[u8] = include_bytes!("../../assets/fonts/Noto-COLRv1.ttf");
/// Noto Color Emoji as bitmaps, the form swash draws.
#[cfg(target_os = "linux")]
#[expect(clippy::large_include_file, reason = "every emoji is in the one file")]
const EMOJI_FILE: &[u8] = include_bytes!("../../assets/fonts/NotoColorEmoji.ttf");

/// The platform text system refused a font file.
#[derive(Debug, thiserror::Error)]
#[error("couldn't load the embedded fonts: {message}")]
pub struct FontError {
    /// The text system's reason.
    message: String,
}

/// Adds the four families to the app's text system.
///
/// # Errors
///
/// [`FontError`] when the text system can't read one of the files.
pub fn register(cx: &App) -> Result<(), FontError> {
    // Windows draws emoji with its own family, so no file of them ships.
    #[cfg(not(target_os = "windows"))]
    let files = FILES.iter().copied().chain([EMOJI_FILE]);
    #[cfg(target_os = "windows")]
    let files = FILES.iter().copied();
    cx.text_system()
        .add_fonts(files.map(Cow::Borrowed).collect())
        .map_err(|error| FontError {
            message: error.to_string(),
        })
}

/// The one list every text style shares.
static EMOJI_FALLBACKS: LazyLock<FontFallbacks> = LazyLock::new(|| FontFallbacks::from_fonts(vec![EMOJI.to_owned()]));

/// The fonts that draw what a family lacks, in order: the emoji family, so
/// an emoji looks the same on macOS and Linux, and as Windows draws it there.
#[must_use]
pub fn emoji_fallbacks() -> FontFallbacks {
    EMOJI_FALLBACKS.clone()
}
