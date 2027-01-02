//! A remote participant's audio track, read into the mix the call plays.

use futures_util::StreamExt as _;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::prelude::RtcAudioTrack;
use loaf_codecs::audio::{Mix, PLAYED_CHANNELS, SAMPLE_RATE, TrackId};
use tokio::task::JoinHandle;

/// A track being read into the mix. Dropped, it stops and leaves the mix.
pub(in crate::platform::media_engine) struct TrackReader {
    /// The track's name in the mix.
    id: TrackId,
    /// The mix it is read into.
    mix: Mix,
    /// The task that reads it.
    reading: JoinHandle<()>,
}

impl TrackReader {
    /// Reads `track` into `mix` as `id`, at the rate and in the channels
    /// the mix plays, from now until this is dropped.
    pub(in crate::platform::media_engine) fn start(track: RtcAudioTrack, id: TrackId, mix: Mix) -> Self {
        let rate = i32::try_from(SAMPLE_RATE).unwrap_or(i32::MAX);
        let channels = i32::try_from(PLAYED_CHANNELS).unwrap_or(i32::MAX);
        let mut frames = NativeAudioStream::new(track, rate, channels);
        let played = mix.clone();
        let reading = tokio::spawn(async move {
            let mut samples = Vec::new();
            while let Some(frame) = frames.next().await {
                samples.clear();
                samples.extend(frame.data.iter().copied().map(full_scale));
                played.push(id, &samples);
            }
        });
        Self { id, mix, reading }
    }

    /// Plays the track at `gain` from now; 1 is as sent.
    pub(in crate::platform::media_engine) fn set_gain(&self, gain: f32) {
        self.mix.set_gain(self.id, gain);
    }
}

impl Drop for TrackReader {
    fn drop(&mut self) {
        self.reading.abort();
        self.mix.remove(self.id);
    }
}

/// A 16-bit sample on the scale the mix takes, where 1 is full scale.
#[expect(clippy::float_arithmetic, reason = "a sample as a fraction of full scale")]
fn full_scale(sample: i16) -> f32 {
    f32::from(sample) / 32_768.0
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn full_scale_is_within_one() {
        assert!((-1.0..=1.0).contains(&full_scale(i16::MIN)));
        assert!((-1.0..=1.0).contains(&full_scale(i16::MAX)));
        assert!(full_scale(i16::MAX) > 0.99);
    }
}
