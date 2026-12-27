//! The call's sound as Loaf plays it: every voice and share mixed at the
//! volume set for it.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::Mutex;

use futures_util::StreamExt as _;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::audio_track::RtcAudioTrack;
use loaf_core::calls::PlayedVolume;
use tokio::select;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::sleep;

use super::pipeline::SAMPLE_RATE;
use crate::messages;
use crate::platform::media_engine::{Sound, lock};

/// Samples a track may wait with before its oldest are dropped: 100 ms at
/// [`SAMPLE_RATE`], so a track that arrives faster than it is played never
/// falls behind more.
const MOST_WAITING: usize = 4_800;

/// Which connection a track is on, told apart from the others the engine
/// has open.
pub(super) type ConnectionId = u64;

/// One track as the mix knows it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TrackKey {
    /// The connection it is on.
    pub connection: ConnectionId,
    /// Its id on that connection.
    pub sid: String,
}

/// One track's sound, waiting to be played.
struct Waiting {
    /// Whose it is.
    identity: String,
    /// Which of their sounds it is.
    sound: Sound,
    /// Its samples not yet played, oldest first.
    samples: VecDeque<f32>,
}

/// Every track's sound, mixed as it is played.
#[derive(Default)]
pub(super) struct Mix {
    /// Each track's sound, in a steady order so a mix sums the same way
    /// each time.
    tracks: BTreeMap<TrackKey, Waiting>,
    /// What each person's sounds are played at, where it was set; 1 is
    /// as sent.
    gains: HashMap<(String, Sound), f32>,
}

impl Mix {
    /// Takes in `samples` of the track `key`, `sound` of `identity`.
    pub(super) fn push(&mut self, key: TrackKey, identity: &str, sound: Sound, samples: &[f32]) {
        let waiting = self.tracks.entry(key).or_insert_with(|| Waiting {
            identity: identity.to_owned(),
            sound,
            samples: VecDeque::new(),
        });
        waiting.samples.extend(samples);
        let over = waiting.samples.len().saturating_sub(MOST_WAITING);
        waiting.samples.drain(..over);
    }

    /// Stops playing the track `key`.
    pub(super) fn remove(&mut self, key: &TrackKey) {
        self.tracks.remove(key);
    }

    /// Plays `sound` of `identity` at `volume`.
    pub(super) fn set_volume(&mut self, identity: &str, sound: Sound, volume: PlayedVolume) {
        self.gains.insert((identity.to_owned(), sound), gain(volume));
    }

    /// Fills `out` with the next samples of every track, mixed; silence
    /// where none has any.
    #[expect(clippy::float_arithmetic, reason = "mixing is arithmetic on samples")]
    pub(super) fn fill(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        for waiting in self.tracks.values_mut() {
            let gain = self
                .gains
                .get(&(waiting.identity.clone(), waiting.sound))
                .copied()
                .unwrap_or(1.0);
            let taken = waiting.samples.len().min(out.len());
            for (mixed, sample) in out.iter_mut().zip(waiting.samples.drain(..taken)) {
                *mixed += sample * gain;
            }
        }
        for mixed in out.iter_mut() {
            *mixed = mixed.clamp(-1.0, 1.0);
        }
    }
}

/// `volume` as what samples are multiplied by: 1 is as sent.
#[expect(clippy::float_arithmetic, reason = "a gain is a float")]
fn gain(volume: PlayedVolume) -> f32 {
    f32::from(volume.percent()) / 100.0
}

/// Puts `now` in `health`, telling those who watch it only when it is
/// news.
fn tell(health: &watch::Sender<Option<String>>, now: Option<String>) {
    health.send_if_modified(|was| {
        let news = *was != now;
        *was = now;
        news
    });
}

/// Reads a remote track's sound into the mix until it is dropped, and
/// takes it out of the mix then.
pub(super) struct Reader {
    /// The task reading it.
    task: JoinHandle<()>,
    /// The mix it is read into.
    mix: Arc<Mutex<Mix>>,
    /// The track as the mix knows it.
    key: TrackKey,
    /// Whose it is.
    identity: String,
}

impl Reader {
    /// Reads `track`, `sound` of `identity`, into `mix` as `key`. Needs a
    /// Tokio runtime.
    pub(super) fn start(
        track: RtcAudioTrack,
        mix: Arc<Mutex<Mix>>,
        key: TrackKey,
        identity: String,
        sound: Sound,
    ) -> Self {
        let task = tokio::spawn({
            let (mix, key, identity) = (Arc::clone(&mix), key.clone(), identity.clone());
            async move {
                let rate = i32::try_from(SAMPLE_RATE).unwrap_or(i32::MAX);
                let mut frames = NativeAudioStream::new(track, rate, 1);
                while let Some(frame) = frames.next().await {
                    let samples: Vec<f32> = frame.data.iter().copied().map(sample).collect();
                    lock(&mix).push(key.clone(), &identity, sound, &samples);
                }
            }
        });
        Self {
            task,
            mix,
            key,
            identity,
        }
    }

    /// Whose track it reads.
    pub(super) fn identity(&self) -> &str {
        &self.identity
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.task.abort();
        lock(&self.mix).remove(&self.key);
    }
}

/// A 16-bit sample as a float from -1 to 1.
#[expect(clippy::float_arithmetic, reason = "samples are converted to floats")]
fn sample(pcm: i16) -> f32 {
    f32::from(pcm) / 32_768.0
}

/// How long a stream waits before it is tried again the first time.
pub(super) const FIRST_WAIT: Duration = Duration::from_secs(1);

/// The longest a stream waits before it is tried again: each wait doubles
/// up to it.
pub(super) const LONGEST_WAIT: Duration = Duration::from_secs(8);

/// What happened to a stream [`supervise`] keeps running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StreamEvent {
    /// It started.
    Started,
    /// It stopped, for the reason `PipeWire` gave.
    Stopped(String),
    /// It couldn't be started, for this reason.
    NotStarted(String),
}

/// A report for [`supervise`] that keeps whether the call's sound plays in
/// `health`: `None` while it does, why not while it doesn't.
pub(super) fn playback_health(health: watch::Sender<Option<String>>) -> impl FnMut(StreamEvent) {
    move |event| {
        let now = match event {
            StreamEvent::Started => None,
            StreamEvent::Stopped(cause) => Some(messages::pipewire_stopped_playing(&cause)),
            StreamEvent::NotStarted(cause) => Some(cause),
        };
        tell(&health, now);
    }
}

/// Keeps a stream running for as long as this runs: starts one with
/// `start`, and starts one again whenever it stops or can't be started,
/// waiting longer each time it failed in a row. `start` gets where the
/// stream tells why it stopped, in `PipeWire`'s words, and gives back the
/// stream, which runs until it is dropped, or why it couldn't be started.
/// Each of these goes to `report`. Each change of `restart` starts the
/// stream anew, at once.
pub(super) async fn supervise<S>(
    mut start: impl FnMut(UnboundedSender<String>) -> Result<S, String>,
    mut restart: watch::Receiver<()>,
    mut report: impl FnMut(StreamEvent),
) {
    let mut wait = FIRST_WAIT;
    loop {
        let (stops, mut stopped) = unbounded_channel();
        match start(stops) {
            Ok(stream) => {
                report(StreamEvent::Started);
                wait = FIRST_WAIT;
                select! {
                    cause = stopped.recv() => {
                        drop(stream);
                        // The stream's sender goes with its thread.
                        let cause = cause.unwrap_or_else(|| "its thread ended".to_owned());
                        report(StreamEvent::Stopped(cause));
                    }
                    changed = restart.changed() => {
                        drop(stream);
                        if changed.is_err() {
                            return;
                        }
                        continue;
                    }
                }
            }
            Err(cause) => report(StreamEvent::NotStarted(cause)),
        }
        select! {
            () = sleep(wait) => wait = wait.saturating_mul(2).min(LONGEST_WAIT),
            changed = restart.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use std::sync::Mutex;

    use loaf_core::calls::{PersonVolume, Volume};
    use tokio::task::yield_now;
    use tokio::time::{Instant, advance};

    use super::*;

    fn key(connection: ConnectionId, sid: &str) -> TrackKey {
        TrackKey {
            connection,
            sid: sid.to_owned(),
        }
    }

    fn volume(percent: u8) -> PlayedVolume {
        Volume::default().played_with(PersonVolume::try_from(percent).unwrap())
    }

    fn filled(mix: &mut Mix, samples: usize) -> Vec<f32> {
        let mut out = vec![1.0_f32; samples];
        mix.fill(&mut out);
        out
    }

    #[test]
    fn tracks_play_together() {
        let mut mix = Mix::default();
        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &[0.25, 0.25]);
        mix.push(key(1, "b"), "@b:x:B", Sound::Voice, &[0.5, -0.25]);

        assert_eq!(filled(&mut mix, 2), [0.75, 0.0]);
    }

    #[test]
    fn a_track_is_played_once() {
        let mut mix = Mix::default();
        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &[0.5]);
        assert_eq!(filled(&mut mix, 1), [0.5]);

        assert_eq!(filled(&mut mix, 1), [0.0]);
    }

    #[test]
    fn a_person_is_played_at_the_volume_set_for_them() {
        let mut mix = Mix::default();
        mix.set_volume("@a:x:A", Sound::Voice, volume(50));
        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &[0.5]);
        mix.push(key(1, "b"), "@b:x:B", Sound::Voice, &[0.5]);

        assert_eq!(filled(&mut mix, 1), [0.75]);
    }

    #[test]
    fn a_share_is_played_apart_from_its_persons_voice() {
        let mut mix = Mix::default();
        mix.set_volume("@a:x:A", Sound::Voice, volume(0));
        mix.push(key(1, "share"), "@a:x:A", Sound::Share, &[0.5]);

        assert_eq!(filled(&mut mix, 1), [0.5]);
    }

    #[test]
    fn a_volume_set_before_the_track_comes_applies_to_it() {
        let mut mix = Mix::default();
        mix.set_volume("@a:x:A", Sound::Voice, volume(200));

        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &[0.25]);

        assert_eq!(filled(&mut mix, 1), [0.5]);
    }

    #[test]
    fn a_mix_too_loud_is_held_at_full_scale() {
        let mut mix = Mix::default();
        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &[0.75, -0.75]);
        mix.push(key(1, "b"), "@b:x:B", Sound::Voice, &[0.75, -0.75]);

        assert_eq!(filled(&mut mix, 2), [1.0, -1.0]);
    }

    #[test]
    fn a_track_that_falls_behind_loses_its_oldest_sound() {
        let mut mix = Mix::default();
        let mut samples = vec![0.5_f32; MOST_WAITING];
        samples.insert(0, 0.25);
        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &samples);

        assert_eq!(filled(&mut mix, 1), [0.5]);
        assert_eq!(filled(&mut mix, MOST_WAITING).last(), Some(&0.0));
    }

    #[test]
    fn a_removed_track_is_silent() {
        let mut mix = Mix::default();
        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &[0.5]);
        mix.push(key(1, "b"), "@b:x:B", Sound::Voice, &[0.25]);

        mix.remove(&key(1, "a"));

        assert_eq!(filled(&mut mix, 1), [0.25]);
    }

    #[test]
    fn tracks_of_the_same_id_on_two_connections_are_apart() {
        let mut mix = Mix::default();
        mix.push(key(1, "a"), "@a:x:A", Sound::Voice, &[0.5]);
        mix.push(key(2, "a"), "@b:x:B", Sound::Voice, &[0.25]);

        mix.remove(&key(1, "a"));

        assert_eq!(filled(&mut mix, 1), [0.25]);
    }

    /// A stream that plays until it is dropped.
    struct FakeStream(Arc<Mutex<Starts>>);

    impl Drop for FakeStream {
        fn drop(&mut self) {
            let mut starts = self.0.lock().unwrap();
            starts.playing = starts.playing.saturating_sub(1);
        }
    }

    /// What the fake `start` was asked, and how it answers.
    #[derive(Default)]
    struct Starts {
        /// When each start was asked for, oldest first.
        at: Vec<Instant>,
        /// How many streams play.
        playing: usize,
        /// Where the newest stream says why it stopped.
        stops: Option<UnboundedSender<String>>,
        /// Why the next starts fail, first first; empty starts work.
        failures: VecDeque<String>,
    }

    /// `supervise` running with a fake start.
    struct Supervised {
        /// What the fake start was asked.
        starts: Arc<Mutex<Starts>>,
        /// Chooses another output.
        choose: watch::Sender<()>,
        /// Whether it plays.
        healths: watch::Receiver<Option<String>>,
        /// The task supervising.
        task: JoinHandle<()>,
    }

    /// Runs `supervise` with a fake start that fails as `failures` say, then
    /// works.
    fn supervised(failures: &[&str]) -> Supervised {
        let starts = Arc::new(Mutex::new(Starts {
            failures: failures.iter().map(|&cause| cause.to_owned()).collect(),
            ..Starts::default()
        }));
        let (choose, chosen) = watch::channel(());
        let (health, healths) = watch::channel(Some("not started yet".to_owned()));
        let task = tokio::spawn(supervise(
            {
                let starts = Arc::clone(&starts);
                move |stops| {
                    let mut state = starts.lock().unwrap();
                    state.at.push(Instant::now());
                    if let Some(cause) = state.failures.pop_front() {
                        return Err(cause);
                    }
                    state.playing = state.playing.saturating_add(1);
                    state.stops = Some(stops);
                    Ok(FakeStream(Arc::clone(&starts)))
                }
            },
            chosen,
            playback_health(health),
        ));
        Supervised {
            starts,
            choose,
            healths,
            task,
        }
    }

    /// Lets every task run as far as it can with the clock where it is.
    async fn settle() {
        for _ in 0..10_u8 {
            yield_now().await;
        }
    }

    /// The waits between the starts asked for so far.
    fn waits(starts: &Mutex<Starts>) -> Vec<Duration> {
        let at = starts.lock().unwrap().at.clone();
        at.windows(2).map(|pair| pair[1].duration_since(pair[0])).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_starts_plays() {
        let Supervised {
            starts,
            choose: _choose,
            healths,
            task: _task,
        } = supervised(&[]);
        settle().await;

        assert_eq!(*healths.borrow(), None);
        assert_eq!(starts.lock().unwrap().playing, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_stops_is_lost_with_its_reason_then_started_again() {
        let Supervised {
            starts,
            choose: _choose,
            healths,
            task: _task,
        } = supervised(&[]);
        settle().await;

        let stops = starts.lock().unwrap().stops.take().unwrap();
        stops.send("connection reset".to_owned()).unwrap();
        settle().await;
        assert_eq!(
            *healths.borrow(),
            Some(messages::pipewire_stopped_playing("connection reset"))
        );
        assert_eq!(starts.lock().unwrap().playing, 0);

        advance(FIRST_WAIT).await;
        settle().await;
        assert_eq!(*healths.borrow(), None);
        assert_eq!(starts.lock().unwrap().playing, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_cant_start_says_why() {
        let Supervised {
            starts: _,
            choose: _choose,
            healths,
            task: _,
        } = supervised(&["no outputs"]);
        settle().await;

        assert_eq!(*healths.borrow(), Some("no outputs".to_owned()));
    }

    #[tokio::test(start_paused = true)]
    async fn each_failure_in_a_row_waits_twice_as_long_up_to_the_longest() {
        let Supervised {
            starts,
            choose: _choose,
            healths: _healths,
            task: _task,
        } = supervised(&["a", "b", "c", "d", "e"]);
        settle().await;

        let just_short = Duration::from_millis(1);
        for (tried, wait) in (1_usize..).zip([1, 2, 4, 8, 8].map(Duration::from_secs)) {
            advance(wait.saturating_sub(just_short)).await;
            settle().await;
            assert_eq!(starts.lock().unwrap().at.len(), tried, "too soon after {wait:?}");
            advance(just_short).await;
            settle().await;
            assert_eq!(
                starts.lock().unwrap().at.len(),
                tried.saturating_add(1),
                "after {wait:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_played_waits_the_first_wait_again() {
        let Supervised {
            starts,
            choose: _choose,
            healths: _healths,
            task: _task,
        } = supervised(&["a"]);
        settle().await;
        advance(FIRST_WAIT).await;
        settle().await;
        assert_eq!(starts.lock().unwrap().playing, 1);

        let stops = starts.lock().unwrap().stops.take().unwrap();
        stops.send("gone".to_owned()).unwrap();
        settle().await;
        advance(FIRST_WAIT).await;
        settle().await;

        assert_eq!(waits(&starts).last(), Some(&FIRST_WAIT));
        assert_eq!(starts.lock().unwrap().playing, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn another_output_chosen_moves_the_stream_without_losing_it() {
        let Supervised {
            starts,
            choose,
            healths,
            task: _task,
        } = supervised(&[]);
        settle().await;
        let mut changes = healths.clone();
        changes.mark_unchanged();

        choose.send_replace(());
        settle().await;

        assert_eq!(starts.lock().unwrap().at.len(), 2);
        assert_eq!(starts.lock().unwrap().playing, 1);
        assert_eq!(*healths.borrow(), None);
        assert!(!changes.has_changed().unwrap(), "playback was never lost");
    }

    #[tokio::test(start_paused = true)]
    async fn an_output_chosen_while_waiting_is_tried_at_once() {
        let Supervised {
            starts,
            choose,
            healths,
            task: _task,
        } = supervised(&["a"]);
        settle().await;

        choose.send_replace(());
        settle().await;

        assert_eq!(starts.lock().unwrap().at.len(), 2);
        assert_eq!(*healths.borrow(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_supervision_stops_the_stream() {
        let Supervised {
            starts,
            choose: _choose,
            healths: _healths,
            task,
        } = supervised(&[]);
        settle().await;

        task.abort();
        settle().await;

        assert_eq!(starts.lock().unwrap().playing, 0);
        advance(LONGEST_WAIT).await;
        settle().await;
        assert_eq!(starts.lock().unwrap().at.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_started_again_after_it_stopped_says_it_started() {
        let reports = Arc::new(Mutex::new(Vec::new()));
        let (_choose, chosen) = watch::channel(());
        let stops = Arc::new(Mutex::new(None));
        let _task = tokio::spawn(supervise(
            {
                let stops = Arc::clone(&stops);
                move |stopped| {
                    *stops.lock().unwrap() = Some(stopped);
                    Ok::<(), String>(())
                }
            },
            chosen,
            {
                let reports = Arc::clone(&reports);
                move |event| reports.lock().unwrap().push(event)
            },
        ));
        settle().await;

        let stopped = stops.lock().unwrap().take().unwrap();
        stopped.send("connection reset".to_owned()).unwrap();
        settle().await;
        advance(FIRST_WAIT).await;
        settle().await;

        assert_eq!(
            *reports.lock().unwrap(),
            vec![
                StreamEvent::Started,
                StreamEvent::Stopped("connection reset".to_owned()),
                StreamEvent::Started,
            ]
        );
    }
}
