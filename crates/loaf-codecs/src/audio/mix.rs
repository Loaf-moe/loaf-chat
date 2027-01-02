//! Every remote track of a call, summed into what the output plays.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::PLAYED_CHANNELS;

/// The most samples of one track that wait to be played: 100 ms. A track
/// that arrives faster than the output plays loses its oldest beyond this.
const MOST_WAITING: usize = 4_800 * PLAYED_CHANNELS;

/// One track in a [`Mix`], named by whoever pushes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrackId(pub u64);

/// One track's samples yet to be played, and how loud it plays.
#[derive(Debug)]
struct Track {
    /// Interleaved stereo, oldest first.
    waiting: VecDeque<f32>,
    /// What each sample is multiplied by; 1 plays it as pushed.
    gain: f32,
}

impl Track {
    /// A track with nothing to play, at the gain it was pushed with.
    fn new() -> Self {
        Self {
            waiting: VecDeque::with_capacity(MOST_WAITING),
            gain: 1.0,
        }
    }

    /// Adds `samples` to what waits, losing the oldest beyond 100 ms.
    fn push(&mut self, samples: &[f32]) {
        let newest = samples
            .get(samples.len().saturating_sub(MOST_WAITING)..)
            .unwrap_or(samples);
        let over = self
            .waiting
            .len()
            .saturating_add(newest.len())
            .saturating_sub(MOST_WAITING);
        // Whole stereo pairs, so left stays left.
        let dropped = over.next_multiple_of(PLAYED_CHANNELS).min(self.waiting.len());
        self.waiting.drain(..dropped);
        self.waiting.extend(newest);
    }
}

/// The tracks a call plays. Clones share the one mix: one is pushed to as
/// tracks arrive, another fills the output.
#[derive(Debug, Clone, Default)]
pub struct Mix(Arc<Mutex<BTreeMap<TrackId, Track>>>);

impl Mix {
    /// The tracks. A thread that panicked while holding them left them
    /// whole: each change is one step.
    fn tracks(&self) -> MutexGuard<'_, BTreeMap<TrackId, Track>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `samples`, interleaved stereo at 48000 Hz, to what `track` has
    /// yet to play.
    pub fn push(&self, track: TrackId, samples: &[f32]) {
        self.tracks().entry(track).or_insert_with(Track::new).push(samples);
    }

    /// Has `track` play at `gain` from now, whether or not any of it was
    /// pushed yet.
    pub fn set_gain(&self, track: TrackId, gain: f32) {
        self.tracks().entry(track).or_insert_with(Track::new).gain = gain;
    }

    /// Forgets `track`: what it had waiting and its gain.
    pub fn remove(&self, track: TrackId) {
        self.tracks().remove(&track);
    }

    /// Fills `out` with the next samples of every track summed, held
    /// within full scale. A track with nothing waiting adds silence.
    #[expect(clippy::float_arithmetic, reason = "mixing is a sum of samples, each times its gain")]
    pub fn fill(&self, out: &mut [f32]) {
        out.fill(0.0);
        for track in self.tracks().values_mut() {
            let gain = track.gain;
            let playing = out.len().min(track.waiting.len());
            for (sample, played) in out.iter_mut().zip(track.waiting.drain(..playing)) {
                *sample += played * gain;
            }
        }
        for sample in out {
            *sample = sample.clamp(-1.0, 1.0);
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;

    /// What `mix` plays next, `samples` long.
    fn filled(mix: &Mix, samples: usize) -> Vec<f32> {
        let mut out = vec![9.0; samples];
        mix.fill(&mut out);
        out
    }

    #[test]
    fn tracks_play_together() {
        let mix = Mix::default();
        mix.push(TrackId(1), &[0.25; 4]);
        mix.push(TrackId(2), &[0.5; 4]);
        assert_eq!(filled(&mix, 4), [0.75; 4]);
    }

    #[test]
    fn a_track_is_played_once() {
        let mix = Mix::default();
        mix.push(TrackId(1), &[0.25; 4]);
        assert_eq!(filled(&mix, 4), [0.25; 4]);
        assert_eq!(filled(&mix, 4), [0.0; 4]);
    }

    #[test]
    fn a_gain_applies_and_waits_for_its_track() {
        let mix = Mix::default();
        mix.set_gain(TrackId(1), 0.5);
        mix.push(TrackId(1), &[0.8; 2]);
        assert_eq!(filled(&mix, 2), [0.4; 2]);
    }

    #[test]
    fn a_sum_too_loud_is_held_at_full_scale() {
        let mix = Mix::default();
        mix.push(TrackId(1), &[0.9, -0.9]);
        mix.push(TrackId(2), &[0.9, -0.9]);
        assert_eq!(filled(&mix, 2), [1.0, -1.0]);
    }

    #[test]
    fn a_track_that_falls_behind_loses_its_oldest() {
        let mix = Mix::default();
        // 150 ms, each sample its own place in the track.
        let ramp: Vec<f32> = (0..14_400_u16).map(|place| f32::from(place) / 16_384.0).collect();
        mix.push(TrackId(1), &ramp);
        assert_eq!(filled(&mix, 1), [f32::from(4_800_u16) / 16_384.0]);
    }

    #[test]
    fn a_track_with_nothing_is_silent() {
        let mix = Mix::default();
        mix.push(TrackId(1), &[0.5; 2]);
        mix.push(TrackId(2), &[0.25; 4]);
        assert_eq!(filled(&mix, 4), [0.75, 0.75, 0.25, 0.25]);
    }

    #[test]
    fn a_removed_track_is_silent() {
        let mix = Mix::default();
        mix.push(TrackId(1), &[0.5; 2]);
        mix.remove(TrackId(1));
        assert_eq!(filled(&mix, 2), [0.0; 2]);
    }
}
