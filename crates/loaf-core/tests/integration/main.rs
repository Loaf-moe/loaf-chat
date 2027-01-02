//! loaf-core's integration tests: the real Core on a temp data dir, its
//! platform ports faked in memory, against matrix-sdk's mock homeserver.
//! They see only the crate's public API.

extern crate alloc;

#[cfg(test)]
mod browser;
#[cfg(test)]
mod calls;
#[cfg(test)]
mod discovery;
#[cfg(test)]
mod keeping_the_session;
#[cfg(test)]
mod lists;
#[cfg(test)]
mod logs;
#[cfg(test)]
mod one_at_a_time;
#[cfg(test)]
mod password;
#[cfg(test)]
mod profile;
#[cfg(test)]
mod settings;
#[cfg(test)]
mod stores;
#[cfg(test)]
mod support;
#[cfg(test)]
mod sync;
#[cfg(test)]
mod timeline;
#[cfg(test)]
mod timings;
#[cfg(test)]
mod voice;
