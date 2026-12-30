//! Loaf Chat for Linux, macOS and Windows. macOS and Linux are built so far;
//! on Windows the library is empty.
//!
//! `main.rs` calls [`run`]. Integration tests start a [`Bridge`] on their own
//! ports and open the app's window with [`init`] and [`open_window`].

#![cfg(any(target_os = "macos", target_os = "linux"))]

#[cfg(all(target_os = "linux", not(any(feature = "x11", feature = "wayland"))))]
compile_error!("loaf-desktop on Linux needs the `x11` feature, the `wayland` feature, or both");

extern crate alloc;

mod app;
mod bridge;
mod features;
mod frames;
mod identity;
pub mod messages;
mod platform;
mod quit;
#[cfg(target_os = "linux")]
mod single_instance;
mod startup;
mod test_support;
pub mod ui;

pub use bridge::{Bridge, BridgeError, Latest, ObservedCall, ObservedProfile, ObservedRows, ObservedSync};
pub use features::settings::SETTINGS_KEYSTROKE;
pub use features::sign_in::LOAF_MOE;
pub use platform::SharePicks;
pub use platform::media_engine::{PictureFrames, PictureSubscription, Wanted};
#[cfg(all(target_os = "linux", feature = "portal"))]
pub use platform::portal::PortalError;
#[cfg(target_os = "linux")]
pub use platform::screen_capture::picks::{
    AskedPick, Away, Monitor, Offer, PickRequest, SharePicker, ShareTarget, SharedWindow, Thumbnails, share_picks,
};
pub use platform::system_settings::{Scheme, SystemAppearance, Unavailable};
pub use quit::{QUIT_KEYSTROKE, install as install_quit};
pub use startup::{Failure, init, open_window, refocus, run};
