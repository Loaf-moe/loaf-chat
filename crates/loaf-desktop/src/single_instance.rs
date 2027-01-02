//! One copy of the app at a time: the first copy listens where a later
//! launch looks, and a launch that finds it there tells it and exits. On
//! Linux that place is a Unix socket, on Windows a named pipe. macOS gets
//! this from its bundle.

#[cfg(target_os = "windows")]
mod named_pipe;
#[cfg(target_os = "linux")]
mod unix_socket;

#[cfg(target_os = "windows")]
pub use named_pipe::{Instance, claim, pipe_name};
#[cfg(target_os = "linux")]
pub use unix_socket::{Instance, claim, claim_once_free};

/// Who the running copy is.
pub enum Claim {
    /// This process: no copy was running.
    First(Instance),
    /// Another process, which has been told about this launch.
    Running,
}
