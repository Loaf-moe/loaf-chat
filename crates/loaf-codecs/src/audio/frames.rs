//! The microphone's samples as a device gives them, made into the frames a
//! call sends.

use alloc::vec::Vec;

use super::FRAME_SAMPLES;

/// Cuts a run of samples that comes in buffers of any size into frames of
/// 10 ms, keeping what is left of one buffer for the next.
#[derive(Debug)]
pub struct FrameCutter {
    /// The frame being filled.
    frame: [i16; FRAME_SAMPLES],
    /// How many of its samples are filled.
    filled: usize,
}

impl Default for FrameCutter {
    fn default() -> Self {
        Self {
            frame: [0; FRAME_SAMPLES],
            filled: 0,
        }
    }
}

impl FrameCutter {
    /// How many frames taking in `samples` more samples completes.
    #[must_use]
    pub fn completes(&self, samples: usize) -> usize {
        self.filled
            .saturating_add(samples)
            .checked_div(FRAME_SAMPLES)
            .unwrap_or(0)
    }

    /// Takes `samples` in, calling `frame` with each frame they complete.
    pub fn cut(&mut self, mut samples: &[i16], mut frame: impl FnMut(&[i16; FRAME_SAMPLES])) {
        while !samples.is_empty() {
            let Some(unfilled) = self.frame.get_mut(self.filled..) else {
                return;
            };
            let (taken, rest) = samples.split_at(unfilled.len().min(samples.len()));
            if let Some(filling) = unfilled.get_mut(..taken.len()) {
                filling.copy_from_slice(taken);
            }
            self.filled = self.filled.saturating_add(taken.len());
            samples = rest;
            if self.filled == FRAME_SAMPLES {
                frame(&self.frame);
                self.filled = 0;
            }
        }
    }
}

/// Makes `out` the first channel of `interleaved`, which has `channels`
/// channels, as 16-bit samples. A sample past full scale is held there.
pub fn first_channel(interleaved: &[f32], channels: usize, out: &mut Vec<i16>) {
    out.clear();
    out.extend(interleaved.iter().step_by(channels.max(1)).copied().map(sixteen_bit));
}

/// `sample`, where 1 is full scale, as a 16-bit sample.
#[expect(
    clippy::float_arithmetic,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a sample held within -1..=1 times 32767 is within an i16"
)]
pub(super) fn sixteen_bit(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec::Vec;

    use super::*;

    #[test]
    fn a_buffer_completes_the_frames_it_fills_with_what_was_left() {
        let mut cutter = FrameCutter::default();
        assert_eq!(cutter.completes(479), 0);
        cutter.cut(&[0; 479], |_| {});

        assert_eq!(cutter.completes(1), 1);
        assert_eq!(cutter.completes(480), 1);
        assert_eq!(cutter.completes(481), 2);
    }

    #[test]
    fn buffers_of_any_size_become_whole_frames() {
        let samples: Vec<i16> = (0..960).collect();
        let mut cutter = FrameCutter::default();
        let mut frames: Vec<Vec<i16>> = Vec::new();
        cutter.cut(&samples[..700], |frame| frames.push(frame.to_vec()));
        cutter.cut(&samples[700..], |frame| frames.push(frame.to_vec()));
        assert_eq!(frames.len(), 2);
        assert_eq!(frames.concat(), samples);
    }

    #[test]
    fn three_channels_become_the_first() {
        let mut out = Vec::new();
        first_channel(&[0.5, 0.1, 0.1, -0.5, 0.1, 0.1], 3, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0] > 10_000 && out[1] < -10_000, "{out:?}");
    }

    #[test]
    fn a_sample_past_full_scale_is_held_there() {
        let mut out = Vec::new();
        first_channel(&[2.0, -2.0], 1, &mut out);
        assert_eq!(out, [i16::MAX, -i16::MAX]);
    }
}
