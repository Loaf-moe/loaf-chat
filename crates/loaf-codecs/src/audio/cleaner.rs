//! The step that takes echo and noise out of the microphone where the
//! system has none of its own.

use super::FRAME_SAMPLES;

/// Cleans the microphone of what the speakers played into it, and of
/// noise. Called with every frame, in order, on one thread.
pub trait Cleaner: Send {
    /// Cleans one microphone frame in place. `played` is what the output
    /// got over the same 10 ms, interleaved stereo at 48000 Hz; it is the
    /// cleaner's to work in, and nothing reads it afterwards.
    fn clean(&mut self, microphone: &mut [i16; FRAME_SAMPLES], played: &mut [i16]);
}
