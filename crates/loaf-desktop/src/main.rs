//! Loaf Chat's entry point; the app is the `loaf_desktop` library.

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    loaf_desktop::run();
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {}
