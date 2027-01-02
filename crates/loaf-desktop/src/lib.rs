//! Loaf Chat for Linux, macOS and Windows. Windows builds without calls for
//! now.
//!
//! `main.rs` calls [`run`]. Integration tests start a [`Bridge`] on their own
//! ports and open the app's window with [`init`] and [`open_window`].

extern crate alloc;

mod app;
mod bridge;
mod features;
mod identity;
pub mod messages;
mod platform;
mod quit;
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod single_instance;
mod startup;
#[cfg(test)]
mod test_support;
pub mod ui;
mod updates;

pub use bridge::{
    Bridge, BridgeError, Latest, ObservedCall, ObservedProfile, ObservedRows, ObservedSettings, ObservedSync,
};
pub use features::settings::SETTINGS_KEYSTROKE;
pub use features::sign_in::LOAF_MOE;
pub use platform::PictureFrames;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use platform::media_engine::{PictureSubscription, Wanted};
pub use quit::{QUIT_KEYSTROKE, install as install_quit};
pub use startup::{Failure, init, open_window, refocus, run};
pub use updates::{UpdateBackend, Updates};
