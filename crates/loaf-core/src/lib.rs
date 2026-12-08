//! Loaf Chat's application state and services. No UI or FFI dependencies.

extern crate alloc;

pub mod core;
pub mod ports;
pub mod session;

#[cfg(test)]
mod fakes;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
