//! The Linux microphone's cleaning: `WebRTC`'s audio processing takes out
//! what the speakers played, noise and rumble, and evens the level.

use livekit::webrtc::native::apm::AudioProcessingModule;
use loaf_codecs::audio::{Cleaner, FRAME_SAMPLES, PLAYED_CHANNELS, SAMPLE_RATE};

/// How many channels the microphone has.
const MICROPHONE_CHANNELS: i32 = 1;

/// Cleans the microphone with `WebRTC`'s audio processing.
pub(super) struct WebRtcCleaner {
    /// `WebRTC`'s processing.
    processing: AudioProcessingModule,
    /// Whether a refusal was logged already; one is enough.
    has_logged: bool,
}

impl WebRtcCleaner {
    /// A cleaner with echo cancelling, gain control, the high-pass filter
    /// and noise suppression on.
    pub(super) fn new() -> Self {
        Self {
            processing: AudioProcessingModule::new(true, true, true, true),
            has_logged: false,
        }
    }
}

impl Cleaner for WebRtcCleaner {
    /// A frame `WebRTC` refuses to process is sent as captured.
    fn clean(&mut self, microphone: &mut [i16; FRAME_SAMPLES], played: &mut [i16]) {
        let rate = i32::try_from(SAMPLE_RATE).unwrap_or(i32::MAX);
        let played_channels = i32::try_from(PLAYED_CHANNELS).unwrap_or(i32::MAX);
        let cleaned = self
            .processing
            .process_reverse_stream(played, rate, played_channels)
            .and_then(|()| self.processing.process_stream(microphone, rate, MICROPHONE_CHANNELS));
        if let Err(error) = cleaned
            && !self.has_logged
        {
            self.has_logged = true;
            tracing::warn!(error = error.message, "WebRTC didn't clean the microphone");
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::float_arithmetic,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::arithmetic_side_effects,
    reason = "a test makes a tone and measures how loud it comes out"
)]
mod unit_tests {
    use core::f32::consts::TAU;

    use super::*;

    /// 10 ms of a 440 Hz tone that starts at the frame numbered `frame`,
    /// at `level` of full scale, in `channels` channels.
    fn tone(frame: usize, level: f32, channels: usize) -> Vec<i16> {
        (0..FRAME_SAMPLES)
            .flat_map(|place| {
                let at = (frame * FRAME_SAMPLES + place) as f32 / SAMPLE_RATE as f32;
                let sample = (level * f32::from(i16::MAX) * (TAU * 440.0 * at).sin()) as i16;
                vec![sample; channels]
            })
            .collect()
    }

    /// How loud `samples` are: the root of their mean square.
    fn loudness(samples: &[i16]) -> f32 {
        let squares: f32 = samples.iter().map(|&sample| f32::from(sample).powi(2)).sum();
        (squares / samples.len() as f32).sqrt()
    }

    #[test]
    fn what_the_speakers_played_comes_out_of_the_microphone_quieter() {
        let mut cleaner = WebRtcCleaner::new();
        let (mut before, mut after) = (Vec::new(), Vec::new());

        // Two seconds: the speakers play a tone, and the microphone hears
        // it at half that level.
        for frame in 0..200 {
            let mut played = tone(frame, 0.5, PLAYED_CHANNELS);
            let heard = tone(frame, 0.25, 1);
            let mut microphone = [0; FRAME_SAMPLES];
            microphone.copy_from_slice(&heard);
            cleaner.clean(&mut microphone, &mut played);
            if frame >= 100 {
                before.extend(heard);
                after.extend(microphone);
            }
        }

        assert!(
            loudness(&after) < loudness(&before) / 10.0,
            "the last second came out at {} of {}",
            loudness(&after),
            loudness(&before)
        );
    }
}
