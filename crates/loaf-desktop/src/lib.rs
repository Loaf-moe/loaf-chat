//! Loaf Chat for Linux, macOS and Windows. macOS and Linux are built so far;
//! on Windows the library is empty.
//!
//! `main.rs` calls [`run`]. Integration tests start a [`Bridge`] on their own
//! ports and open the app's window with [`init`] and [`open_window`].

#[cfg(all(target_os = "linux", not(any(feature = "x11", feature = "wayland"))))]
compile_error!("loaf-desktop on Linux needs the `x11` feature, the `wayland` feature, or both");

#[cfg(any(target_os = "macos", target_os = "linux"))]
extern crate alloc;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod app;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod bridge;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod features;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod identity;
pub mod messages;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod platform;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod quit;
#[cfg(target_os = "linux")]
mod single_instance;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod startup;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod ui;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use bridge::{Bridge, BridgeError, Latest, ObservedCall, ObservedProfile, ObservedRows, ObservedSync};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use features::settings::SETTINGS_KEYSTROKE;
pub use features::sign_in::LOAF_MOE;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use platform::media_engine::{PictureFrames, PictureSubscription, Wanted};
#[cfg(all(target_os = "linux", feature = "portal"))]
pub use platform::portal::PortalError;
pub use platform::system_settings::{Scheme, SystemAppearance, Unavailable};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use quit::{QUIT_KEYSTROKE, install as install_quit};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use startup::{Failure, init, open_window, refocus, run};
