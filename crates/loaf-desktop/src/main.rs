//! Loaf Chat for Linux, macOS and Windows. macOS and Linux are built so far;
//! on Windows this is an empty binary.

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
mod ui;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    startup::run();
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {}
