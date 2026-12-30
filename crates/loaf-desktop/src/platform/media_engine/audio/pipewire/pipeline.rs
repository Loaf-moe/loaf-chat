//! What the microphone's sound goes through before it is sent: cut into
//! 10 ms frames, cleaned of the call's own sound and of rumble by `WebRTC`'s
//! echo canceller and high-pass filter, of noise by `RNNoise`, levelled by
//! `WebRTC`'s gain control, and set to the volume that was chosen. A
//! process switched off is skipped.

use alloc::sync::{Arc, Weak};
use std::sync::Mutex;

use livekit::webrtc::native::apm::AudioProcessingModule;
use loaf_core::calls::MicrophoneProcessing;
use nnnoiseless::DenoiseState;

use crate::platform::media_engine::lock;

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

/// The call's sound as it is played, for each capture's echo canceller to
/// take out of the microphone.
#[derive(Default)]
pub(super) struct FarEnd {
    /// Cuts the played sound into frames.
    framer: Framer,
    /// The echo canceller of each capture; one whose capture stopped is let
    /// go at the next frame.
    cancellers: Vec<Weak<Mutex<AudioProcessingModule>>>,
}

impl FarEnd {
    /// Takes in `samples` as they are played, from -1 to 1, and gives each
    /// frame they complete to every echo canceller.
    pub(super) fn played(&mut self, samples: &[f32]) {
        let cancellers = &mut self.cancellers;
        self.framer.push(samples, |frame| {
            let played = frame.map(to_sixteen_bits);
            cancellers.retain(|canceller| {
                let Some(canceller) = canceller.upgrade() else {
                    return false;
                };
                // Each its own copy: the canceller works on what it's given in place.
                let mut copy = played;
                if let Err(error) = lock(&canceller).process_reverse_stream(&mut copy, rate(), 1) {
                    tracing::warn!(%error, "WebRTC's echo canceller couldn't take in the call's sound");
                }
                true
            });
        });
    }
}

/// Cleans the microphone's frames one after another, through the processes
/// that are on.
pub(super) struct Cleaner {
    /// Where the echo canceller is given the call's sound.
    far_end: Arc<Mutex<FarEnd>>,
    /// The processes the last frame went through.
    processing: MicrophoneProcessing,
    /// `WebRTC`'s echo canceller and high-pass filter, which [`FarEnd`]
    /// gives the call's sound as it is played; `None` with both off.
    echo: Option<Arc<Mutex<AudioProcessingModule>>>,
    /// `RNNoise`; `None` with noise suppression off.
    denoise: Option<Denoiser>,
    /// `WebRTC`'s gain control; `None` with it off.
    levelling: Option<AudioProcessingModule>,
}

impl Cleaner {
    /// A cleaner through `processing`, whose echo canceller `far_end`
    /// gives the call's sound.
    pub(super) fn new(far_end: Arc<Mutex<FarEnd>>, processing: MicrophoneProcessing) -> Self {
        let echo = echo_canceller(&far_end, processing);
        Self {
            far_end,
            processing,
            echo,
            denoise: processing.uses_noise_suppression().then(Denoiser::new),
            levelling: processing
                .uses_gain_control()
                .then(|| AudioProcessingModule::new(false, true, false, false)),
        }
    }

    /// The frame to send for `frame`, captured with samples from -1 to 1,
    /// through `processing` and at `gain` times its loudness. `None` for
    /// the first frame `RNNoise` takes.
    #[expect(clippy::float_arithmetic, reason = "the volume works on float samples")]
    pub(super) fn clean(
        &mut self,
        frame: &[f32; FRAME_SAMPLES],
        gain: f32,
        processing: MicrophoneProcessing,
    ) -> Option<[i16; FRAME_SAMPLES]> {
        self.switch_to(processing);
        let mut sound = frame.map(to_sixteen_bits);
        // Echo goes first: RNNoise changes the sound in ways the canceller
        // can't follow.
        if let Some(echo) = &self.echo
            && let Err(error) = lock(echo).process_stream(&mut sound, rate(), 1)
        {
            tracing::warn!(%error, "WebRTC's echo canceller couldn't clean the microphone");
        }
        if let Some(denoise) = &mut self.denoise {
            sound = denoise.clean(&sound)?;
        }
        if let Some(levelling) = &mut self.levelling
            && let Err(error) = levelling.process_stream(&mut sound, rate(), 1)
        {
            tracing::warn!(%error, "WebRTC's gain control couldn't level the microphone");
        }
        Some(sound.map(|sample| to_sample(f32::from(sample) * gain)))
    }

    /// Makes anew each process `processing` switches on or off, or that
    /// it changes.
    fn switch_to(&mut self, processing: MicrophoneProcessing) {
        let was = self.processing;
        if (was.uses_echo_cancellation(), was.uses_high_pass())
            != (processing.uses_echo_cancellation(), processing.uses_high_pass())
        {
            self.echo = echo_canceller(&self.far_end, processing);
        }
        if was.uses_noise_suppression() != processing.uses_noise_suppression() {
            self.denoise = processing.uses_noise_suppression().then(Denoiser::new);
        }
        if was.uses_gain_control() != processing.uses_gain_control() {
            self.levelling = processing
                .uses_gain_control()
                .then(|| AudioProcessingModule::new(false, true, false, false));
        }
        self.processing = processing;
    }
}

/// `WebRTC`'s echo canceller and high-pass filter as `processing` has them,
/// given the call's sound by `far_end`; `None` with both off.
fn echo_canceller(
    far_end: &Mutex<FarEnd>,
    processing: MicrophoneProcessing,
) -> Option<Arc<Mutex<AudioProcessingModule>>> {
    let (echo_cancellation, high_pass) = (processing.uses_echo_cancellation(), processing.uses_high_pass());
    if !echo_cancellation && !high_pass {
        return None;
    }
    let echo = Arc::new(Mutex::new(AudioProcessingModule::new(
        echo_cancellation,
        false,
        high_pass,
        false,
    )));
    let mut far_end = lock(far_end);
    // Stopped captures and replaced cancellers go here too, for when
    // nothing is played.
    far_end.cancellers.retain(|canceller| canceller.strong_count() > 0);
    far_end.cancellers.push(Arc::downgrade(&echo));
    Some(echo)
}

/// `RNNoise`, carrying what it heard from one frame to the next.
struct Denoiser {
    /// Its state.
    state: Box<DenoiseState<'static>>,
    /// Whether it gave its first frame, which fades in and is dropped.
    warmed_up: bool,
}

impl Denoiser {
    /// One that has heard nothing yet.
    fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            warmed_up: false,
        }
    }

    /// `frame` with its noise taken out; `None` for the first.
    fn clean(&mut self, frame: &[i16; FRAME_SAMPLES]) -> Option<[i16; FRAME_SAMPLES]> {
        // RNNoise takes samples in the range of 16-bit ones.
        let scaled = frame.map(f32::from);
        let mut denoised = [0.0; FRAME_SAMPLES];
        self.state.process_frame(&mut denoised, &scaled);
        if !self.warmed_up {
            self.warmed_up = true;
            return None;
        }
        Some(denoised.map(to_sample))
    }
}

/// [`SAMPLE_RATE`] as `WebRTC` takes it.
fn rate() -> i32 {
    i32::try_from(SAMPLE_RATE).unwrap_or(i32::MAX)
}

/// `sample`, from -1 to 1, as a 16-bit one.
#[expect(clippy::float_arithmetic, reason = "the stream's samples are floats")]
pub(super) fn to_sixteen_bits(sample: f32) -> i16 {
    to_sample(sample * f32::from(i16::MAX))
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
    use core::array::from_fn;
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
        framer.push(samples, |frame| {
            sent.extend(cleaner.clean(frame, gain, MicrophoneProcessing::default()));
        });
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
        let mut cleaner = Cleaner::new(Arc::default(), MicrophoneProcessing::default());
        assert_eq!(
            cleaner.clean(&[0.0; FRAME_SAMPLES], 1.0, MicrophoneProcessing::default()),
            None
        );
        assert!(
            cleaner
                .clean(&[0.0; FRAME_SAMPLES], 1.0, MicrophoneProcessing::default())
                .is_some()
        );
    }

    #[test]
    fn a_volume_of_zero_sends_silence() {
        let sent = cleaned(
            &mut Cleaner::new(Arc::default(), MicrophoneProcessing::default()),
            &rumble(FRAME_SAMPLES * 20, 0.5),
            0.0,
        );
        assert!(sent.iter().flatten().all(|&sample| sample == 0));
    }

    #[test]
    fn a_volume_scales_what_is_sent() {
        let captured = rumble(FRAME_SAMPLES * 20, 0.05);
        let full = cleaned(
            &mut Cleaner::new(Arc::default(), MicrophoneProcessing::default()),
            &captured,
            1.0,
        );
        let half = cleaned(
            &mut Cleaner::new(Arc::default(), MicrophoneProcessing::default()),
            &captured,
            0.5,
        );
        for (full, half) in full.iter().flatten().zip(half.iter().flatten()) {
            assert!((i32::from(*full) - 2_i32 * i32::from(*half)).abs() <= 2_i32);
        }
    }

    #[test]
    fn a_volume_past_full_holds_samples_to_their_range_without_wrapping() {
        let captured = rumble(FRAME_SAMPLES * 20, 0.5);
        let full = cleaned(
            &mut Cleaner::new(Arc::default(), MicrophoneProcessing::default()),
            &captured,
            1.0,
        );
        let loud = cleaned(
            &mut Cleaner::new(Arc::default(), MicrophoneProcessing::default()),
            &captured,
            1000.0,
        );
        for (full, loud) in full.iter().flatten().zip(loud.iter().flatten()) {
            assert!(full.signum() == loud.signum() && loud.unsigned_abs() >= full.unsigned_abs());
        }
    }

    /// A frame of `rumble` as the stream gives it.
    fn captured_frame() -> [f32; FRAME_SAMPLES] {
        let samples = rumble(FRAME_SAMPLES, 0.5);
        from_fn(|n| samples[n])
    }

    /// Processing with no process but the ones `on` keeps.
    fn only(on: impl FnOnce(&mut MicrophoneProcessing)) -> MicrophoneProcessing {
        let mut processing = MicrophoneProcessing {
            on: true,
            echo_cancellation: false,
            high_pass: false,
            noise_suppression: false,
            gain_control: false,
        };
        on(&mut processing);
        processing
    }

    #[test]
    fn processing_switched_off_sends_each_frame_as_captured() {
        let processing = MicrophoneProcessing {
            on: false,
            ..MicrophoneProcessing::default()
        };
        let mut cleaner = Cleaner::new(Arc::default(), processing);
        let frame = captured_frame();

        assert_eq!(cleaner.clean(&frame, 1.0, processing), Some(frame.map(to_sixteen_bits)));
    }

    #[test]
    fn every_process_switched_off_sends_each_frame_as_captured() {
        let processing = only(|_| {});
        let mut cleaner = Cleaner::new(Arc::default(), processing);
        let frame = captured_frame();

        assert_eq!(cleaner.clean(&frame, 1.0, processing), Some(frame.map(to_sixteen_bits)));
    }

    #[test]
    fn processing_switched_off_mid_capture_sends_the_next_frame_as_captured() {
        let mut cleaner = Cleaner::new(Arc::default(), MicrophoneProcessing::default());
        let frame = captured_frame();
        cleaner.clean(&frame, 1.0, MicrophoneProcessing::default());

        let off = MicrophoneProcessing {
            on: false,
            ..MicrophoneProcessing::default()
        };
        assert_eq!(cleaner.clean(&frame, 1.0, off), Some(frame.map(to_sixteen_bits)));
    }

    #[test]
    fn noise_suppression_switched_back_on_drops_one_frame_again() {
        let mut cleaner = Cleaner::new(Arc::default(), only(|_| {}));
        let frame = captured_frame();
        assert!(cleaner.clean(&frame, 1.0, only(|_| {})).is_some());

        let denoising = only(|processing| processing.noise_suppression = true);
        assert_eq!(cleaner.clean(&frame, 1.0, denoising), None);
        assert!(cleaner.clean(&frame, 1.0, denoising).is_some());
    }
}
