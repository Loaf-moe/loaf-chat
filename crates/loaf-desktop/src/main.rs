//! Loaf Chat for Linux, macOS and Windows. Only macOS is built so far; on
//! other platforms this is an empty binary.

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
fn main() {
    startup::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
