//! Loaf Chat's application state and services. No UI or FFI dependencies.

extern crate alloc;

/// Joining a voice channel's call and leaving it.
pub mod calls;
pub mod core;
/// What a link-only message's page offers to show.
pub mod links;
pub mod ports;
/// The doubling wait between retries.
mod retry;
pub mod rooms;
pub mod session;
pub mod settings;
pub mod timeline;

#[cfg(any(test, feature = "test-support"))]
pub mod fakes;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
