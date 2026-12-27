//! What the microphone's sound goes through before it is sent: cut into
//! 10 ms frames, cleaned of noise by `RNNoise`, levelled by `WebRTC`'s gain
//! control and high-pass filter, and set to the volume that was chosen.

use livekit::webrtc::native::apm::AudioProcessingModule;
use nnnoiseless::DenoiseState;

/// Samples in one frame: 10 ms at [`SAMPLE_RATE`], one channel. `RNNoise`
/// works on frames of this size, and `WebRTC` takes 10 ms at a time.
pub(super) const FRAME_SAMPLES: usize = DenoiseState::FRAME_SIZE;

/// The rate the microphone is captured and sent at, in Hz.
pub(super) const SAMPLE_RATE: u32 = 48_000;

/// Cuts samples that arrive in any number at a time into whole frames.
#[derive(Default)]
pub(super) struct Framer {
    /// Samples of the frame not yet complete.
    pending: Vec<f32>,
}

impl Framer {
    /// Takes in `samples`, and hands each frame they complete to `frame`.
    pub(super) fn push(&mut self, samples: &[f32], mut frame: impl FnMut(&[f32; FRAME_SAMPLES])) {
        let mut rest = samples;
        while !rest.is_empty() {
            let wanted = FRAME_SAMPLES.saturating_sub(self.pending.len());
            let (taken, after) = rest.split_at(wanted.min(rest.len()));
            self.pending.extend_from_slice(taken);
            rest = after;
            if let Ok(complete) = <&[f32; FRAME_SAMPLES]>::try_from(self.pending.as_slice()) {
                frame(complete);
                self.pending.clear();
            }
        }
    }
}

/// Cleans the microphone's frames one after another.
pub(super) struct Cleaner {
    /// `RNNoise`, which carries what it heard from one frame to the next.
    denoise: Box<DenoiseState<'static>>,
    /// `WebRTC`'s gain control and high-pass filter.
    processing: AudioProcessingModule,
    /// Whether `RNNoise` gave its first frame, which fades in and is dropped.
    warmed_up: bool,
}

impl Default for Cleaner {
    fn default() -> Self {
        Self {
            denoise: DenoiseState::new(),
            // Echo isn't cancelled: that needs the sound played, which
            // `WebRTC` plays itself. RNNoise suppresses the noise.
            processing: AudioProcessingModule::new(false, true, true, false),
            warmed_up: false,
        }
    }
}

impl Cleaner {
    /// The frame to send for `frame`, captured with samples from -1 to 1,
    /// at `gain` times its levelled loudness. `None` for the first frame.
    #[expect(clippy::float_arithmetic, reason = "RNNoise and the volume work on float samples")]
    pub(super) fn clean(&mut self, frame: &[f32; FRAME_SAMPLES], gain: f32) -> Option<[i16; FRAME_SAMPLES]> {
        // RNNoise takes samples in the range of 16-bit ones.
        let scaled = frame.map(|sample| sample * f32::from(i16::MAX));
        let mut denoised = [0.0; FRAME_SAMPLES];
        self.denoise.process_frame(&mut denoised, &scaled);
        if !self.warmed_up {
            self.warmed_up = true;
            return None;
        }
        let mut levelled = denoised.map(to_sample);
        let rate = i32::try_from(SAMPLE_RATE).unwrap_or(i32::MAX);
        if let Err(error) = self.processing.process_stream(&mut levelled, rate, 1) {
            tracing::warn!(%error, "WebRTC's gain control couldn't level the microphone");
        }
        Some(levelled.map(|sample| to_sample(f32::from(sample) * gain)))
    }
}

/// `value` as a 16-bit sample, held to the range one can take.
#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "clamped to the range of i16 first; f32 has no checked conversion"
)]
fn to_sample(value: f32) -> i16 {
    value.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

#[cfg(test)]
#[expect(clippy::float_arithmetic, reason = "test sound is made of float samples")]
mod unit_tests {
    use core::iter::repeat_with;

    use super::*;

    /// Samples up to `amplitude` that sound like a fan's low rumble, the
    /// same on every run.
    fn rumble(count: usize, amplitude: f32) -> Vec<f32> {
        let mut state: u32 = 0x1234_5678;
        let mut level = 0.0_f32;
        repeat_with(|| {
            state = state.wrapping_mul(1_664_525_u32).wrapping_add(1_013_904_223_u32);
            let unit = f32::from(u16::try_from(state >> 16_u32).unwrap_or(0_u16)) / f32::from(u16::MAX);
            level = (level * 0.98_f32 + (unit * 2.0_f32 - 1.0_f32) * 0.2_f32).clamp(-1.0_f32, 1.0_f32);
            level * amplitude
        })
        .take(count)
        .collect()
    }

    /// The frames `cleaner` sends for `samples`, at `gain`.
    fn cleaned(cleaner: &mut Cleaner, samples: &[f32], gain: f32) -> Vec<[i16; FRAME_SAMPLES]> {
        let mut framer = Framer::default();
        let mut sent = Vec::new();
        framer.push(samples, |frame| sent.extend(cleaner.clean(frame, gain)));
        sent
    }

    #[test]
    fn samples_in_uneven_chunks_come_out_as_whole_frames_in_order() {
        let samples: Vec<f32> = (0..FRAME_SAMPLES * 2 + 7)
            .map(|n| f32::from(u16::try_from(n).unwrap_or(0_u16)))
            .collect();
        let mut framer = Framer::default();
        let mut taken = Vec::new();
        for chunk in samples.chunks(333) {
            framer.push(chunk, |frame| taken.push(*frame));
        }
        assert_eq!(taken.len(), 2);
        assert_eq!(taken.concat(), samples[..FRAME_SAMPLES * 2]);
    }

    #[test]
    fn samples_short_of_a_frame_wait_for_the_rest() {
        let mut framer = Framer::default();
        let mut count = 0_u8;
        framer.push(&[0.5; FRAME_SAMPLES - 1], |_| count += 1);
        assert_eq!(count, 0);
        framer.push(&[0.5; 1], |_| count += 1);
        assert_eq!(count, 1);
    }

    #[test]
    fn the_first_frame_is_not_sent() {
        let mut cleaner = Cleaner::default();
        assert_eq!(cleaner.clean(&[0.0; FRAME_SAMPLES], 1.0), None);
        assert!(cleaner.clean(&[0.0; FRAME_SAMPLES], 1.0).is_some());
    }

    #[test]
    fn a_volume_of_zero_sends_silence() {
        let sent = cleaned(&mut Cleaner::default(), &rumble(FRAME_SAMPLES * 20, 0.5), 0.0);
        assert!(sent.iter().flatten().all(|&sample| sample == 0));
    }

    #[test]
    fn a_volume_scales_what_is_sent() {
        let captured = rumble(FRAME_SAMPLES * 20, 0.05);
        let full = cleaned(&mut Cleaner::default(), &captured, 1.0);
        let half = cleaned(&mut Cleaner::default(), &captured, 0.5);
        for (full, half) in full.iter().flatten().zip(half.iter().flatten()) {
            assert!((i32::from(*full) - 2_i32 * i32::from(*half)).abs() <= 2_i32);
        }
    }

    #[test]
    fn a_volume_past_full_holds_samples_to_their_range_without_wrapping() {
        let captured = rumble(FRAME_SAMPLES * 20, 0.5);
        let full = cleaned(&mut Cleaner::default(), &captured, 1.0);
        let loud = cleaned(&mut Cleaner::default(), &captured, 1000.0);
        for (full, loud) in full.iter().flatten().zip(loud.iter().flatten()) {
            assert!(full.signum() == loud.signum() && loud.unsigned_abs() >= full.unsigned_abs());
        }
    }
}
