//! Loaf Chat's entry point; the app is the `loaf_desktop` library.

#[cfg(target_os = "macos")]
fn main() {
    loaf_desktop::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
