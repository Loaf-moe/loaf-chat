//! Loaf Chat's entry point; the app is the `loaf_desktop` library.

// A Windows app that opens no console window beside its own.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    loaf_desktop::run();
}
