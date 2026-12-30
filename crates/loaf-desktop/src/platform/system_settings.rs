//! What the system reports of its own light or dark, as the app knows it.

use gpui::Global;

#[cfg(all(target_os = "linux", feature = "portal"))]
pub use self::cache::{read_cache, remove_cache, write_cache};
#[cfg(all(target_os = "linux", feature = "portal"))]
use super::portal::PortalError;

/// Whether, and how, the system's light or dark can be followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemAppearance {
    /// The window's own appearance is the system's.
    Window,
    /// The desktop's settings say `Scheme`: last reported, or cached from
    /// the last launch until the desktop answers.
    Reported(Scheme),
    /// The desktop hasn't answered yet, and nothing is cached.
    Asking,
    /// Nothing reports it, and why.
    Unavailable(Unavailable),
}

impl SystemAppearance {
    /// Whether the system reports its own settings, so the app can follow
    /// them.
    #[must_use]
    pub const fn reports(&self) -> bool {
        matches!(self, Self::Window | Self::Reported(_))
    }
}

impl Global for SystemAppearance {}

/// Light or dark, as the desktop reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// Light, or no preference.
    Light,
    /// Dark.
    Dark,
}

/// Why the system's appearance can't be followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// This build has no portal support.
    NotBuilt,
    /// The settings portal couldn't be reached.
    #[cfg(all(target_os = "linux", feature = "portal"))]
    Portal(PortalError),
}

#[cfg(all(target_os = "linux", feature = "portal"))]
mod cache;
