//! Lora, Outfit and IBM Plex Mono, embedded in the binary.

use alloc::borrow::Cow;

use gpui::App;

/// Headings and the brand line.
pub const DISPLAY: &str = "Lora";
/// Everything in the interface.
pub const BODY: &str = "Outfit";
/// Small uppercase labels.
pub const MONO: &str = "IBM Plex Mono";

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

/// The platform text system refused a font file.
#[derive(Debug, thiserror::Error)]
#[error("couldn't load the embedded fonts: {message}")]
pub struct FontError {
    /// The text system's reason.
    message: String,
}

/// Adds the three families to the app's text system.
///
/// # Errors
///
/// [`FontError`] when the text system can't read one of the files.
pub fn register(cx: &App) -> Result<(), FontError> {
    cx.text_system()
        .add_fonts(FILES.iter().map(|bytes| Cow::Borrowed(*bytes)).collect())
        .map_err(|error| FontError {
            message: error.to_string(),
        })
}
