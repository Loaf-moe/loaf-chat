//! Loaf Chat for Linux, macOS and Windows. Only macOS is built so far; on
//! other platforms the library is empty.
//!
//! `main.rs` calls [`run`]. Integration tests start a [`Bridge`] on their own
//! ports and open the app's window with [`init`] and [`open_window`].

#[cfg(target_os = "macos")]
extern crate alloc;

#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod bridge;
#[cfg(target_os = "macos")]
mod features;
#[cfg(target_os = "macos")]
mod identity;
#[cfg(target_os = "macos")]
mod platform;
#[cfg(target_os = "macos")]
mod quit;
#[cfg(target_os = "macos")]
mod startup;
#[cfg(all(test, target_os = "macos"))]
mod test_support;
#[cfg(target_os = "macos")]
mod ui;

#[cfg(target_os = "macos")]
pub use bridge::{Bridge, BridgeError};
#[cfg(target_os = "macos")]
pub use features::sign_in::LOAF_MOE;
#[cfg(target_os = "macos")]
pub use startup::{Failure, init, open_window, run};
