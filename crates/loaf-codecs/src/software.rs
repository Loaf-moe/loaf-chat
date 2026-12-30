//! Codecs that run on the processor, for a machine with no hardware for
//! one.

use std::thread;

pub(crate) mod av1;
pub(crate) mod h264;
pub(crate) mod vpx;

/// The most threads one frame is decoded on.
const MOST_THREADS: u32 = 4;

/// How many threads a software decoder works a frame on: the processor's,
/// up to four.
fn frame_threads() -> u32 {
    thread::available_parallelism()
        .ok()
        .and_then(|threads| u32::try_from(threads.get()).ok())
        .map_or(1, |threads| threads.min(MOST_THREADS))
}
