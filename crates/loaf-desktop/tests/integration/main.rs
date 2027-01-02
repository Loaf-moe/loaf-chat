//! loaf-desktop's integration tests: the app's real window on a real core,
//! its platform ports faked in memory, against a mock homeserver. They see
//! only the library's public API and find what is on screen by its debug
//! labels: `button <label>`, `field <name>: <text>`, `error: <words>`,
//! `text <words>`, `list-row <name>`, `person <name>`.
extern crate alloc;

#[cfg(test)]
mod another_server;
#[cfg(test)]
mod app;
#[cfg(test)]
mod browser;
#[cfg(test)]
mod channel_list;
#[cfg(test)]
mod conversation;
#[cfg(test)]
mod password;
#[cfg(test)]
mod restore_error;
#[cfg(test)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod share;
// The updater the tests script: only the call stack's systems update.
#[cfg(test)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod scripted_updates;
#[cfg(test)]
mod sign_in;
#[cfg(test)]
mod support;
#[cfg(test)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod updates;
#[cfg(test)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod video;
#[cfg(test)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod voice;
#[cfg(test)]
#[cfg(target_os = "windows")]
mod voice_without_calls;
