//! This device's screen share on a connection.

use alloc::sync::Arc;
use core::task::{Context, Poll};

use livekit::RoomError;
use livekit::id::TrackSid;
use livekit::options::{TrackPublishOptions, VideoCodec, VideoEncoding};
use livekit::participant::LocalParticipant;
use livekit::track::{LocalAudioTrack, LocalTrack, LocalVideoTrack, TrackSource};
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::rtp_sender::VideoEncoderBackend;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use loaf_core::calls::{ShareError, ShareQuality};
use loaf_core::ports::media_engine::{MediaError, ShareUnsent};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;

use super::media_error;
use crate::platform::screen_capture::{ScreenCapture, ShareEnd, ShareSound, Shared};
use crate::ui::video::VideoFeed;

/// The name `LiveKit` knows the share's picture by.
const SHARE_TRACK: &str = "screen";

/// The name `LiveKit` knows the share's sound by.
const SHARE_SOUND_TRACK: &str = "screen-sound";

/// The size the share's track is made for before its first frame; each
/// frame carries its own.
const FIRST_SIZE: VideoResolution = VideoResolution {
    width: 1920,
    height: 1080,
};

/// The most the share's picture is sent at, whatever is chosen: a
/// published track's caps stay as they were set, so they are the largest
/// choice's, and the capture's size and rate decide what is sent.
const SHARE_ENCODING: VideoEncoding = VideoEncoding {
    max_bitrate: 12_000_000,
    max_framerate: 60.0,
};

/// The sample rate the share's sound is captured and sent at.
const SOUND_RATE: u32 = 48_000;

/// The channels the share's sound is captured and sent in.
const SOUND_CHANNELS: u32 = 2;

/// How much sound, in milliseconds, waits to be sent before more is held
/// back: the capture hands it over 20 ms at a time.
const SOUND_QUEUE_MS: u32 = 100;

/// Whether a share is wanted: turned off, one that is starting ends
/// without being sent.
pub(super) struct ShareSwitch {
    /// Whether a share is wanted.
    is_on: watch::Sender<bool>,
}

impl Default for ShareSwitch {
    fn default() -> Self {
        Self {
            is_on: watch::Sender::new(false),
        }
    }
}

impl ShareSwitch {
    /// Wants a share.
    pub(super) fn turn_on(&self) {
        self.is_on.send_replace(true);
    }

    /// Wants none.
    pub(super) fn turn_off(&self) {
        self.is_on.send_replace(false);
    }

    /// Whether a share is wanted.
    pub(super) fn is_on(&self) -> bool {
        *self.is_on.borrow()
    }

    /// Resolves once no share is wanted.
    async fn turned_off(&self) {
        // The switch holds the sender, so the wait can't fail.
        drop(self.is_on.subscribe().wait_for(|is_on| !is_on).await);
    }
}

/// How starting a share went, when nothing failed.
pub(super) enum ShareStart {
    /// What the person picked is captured and sent.
    Started(StartedShare),
    /// The person picked nothing.
    NotPicked,
    /// The share was stopped meanwhile: nothing is sent.
    StoppedMeanwhile,
}

/// A share that is captured and sent.
pub(super) struct StartedShare {
    /// The capture; dropping it stops the share.
    capture: ScreenCapture,
    /// Gets why the capture ended, when it does.
    ends: UnboundedReceiver<CaptureReport>,
    /// The feed the share's frames go into.
    feed: VideoFeed,
    /// The published picture.
    picture: TrackSid,
    /// The published sound.
    sound: TrackSid,
}

impl StartedShare {
    /// The feed the share's frames go into.
    pub(super) const fn feed(&self) -> &VideoFeed {
        &self.feed
    }

    /// Asks the person again what to share.
    pub(super) fn pick_again(&self) {
        self.capture.pick_again();
    }

    /// Captures at `quality` from here on.
    pub(super) fn set_quality(&self, quality: ShareQuality) {
        self.capture.set_quality(quality);
    }

    /// Resolves with why the capture ended, once it has. A capture that
    /// ended without saying why has lost its queue.
    pub(super) fn poll_ended(&mut self, cx: &mut Context<'_>) -> Poll<ShareEnd> {
        loop {
            return match self.ends.poll_recv(cx) {
                Poll::Ready(Some(CaptureReport::Started)) => continue,
                Poll::Ready(Some(CaptureReport::Ended(end))) => Poll::Ready(end),
                Poll::Ready(None) => Poll::Ready(ShareEnd::Failed(ShareError::CaptureStopped {
                    text: "its queue ended".to_owned(),
                })),
                Poll::Pending => Poll::Pending,
            };
        }
    }

    /// Stops capturing, and takes the share's tracks away from the
    /// backend through `participant`. Needs a Tokio runtime.
    pub(super) fn stop(self, participant: LocalParticipant) {
        drop(self.capture);
        tokio::spawn(async move {
            unpublish(&participant, &[self.picture, self.sound]).await;
        });
    }
}

/// What a capture tells the connection.
enum CaptureReport {
    /// The first pick is captured.
    Started,
    /// The capture is over.
    Ended(ShareEnd),
}

/// The share's tracks, and the sources their frames and sound go into.
struct ShareTracks {
    /// The picture's track.
    picture: LocalVideoTrack,
    /// Where the frames go to be sent.
    frames: NativeVideoSource,
    /// The sound's track.
    sound: LocalAudioTrack,
    /// Where the sound goes to be sent.
    samples: NativeAudioSource,
}

impl ShareTracks {
    /// Tracks with nothing in them yet. Needs a Tokio runtime.
    fn new() -> Self {
        let frames = NativeVideoSource::new(FIRST_SIZE, true);
        let picture = LocalVideoTrack::create_video_track(SHARE_TRACK, RtcVideoSource::Native(frames.clone()));
        // The sound is sent as it is: it is no voice to clean up.
        let unprocessed = AudioSourceOptions {
            echo_cancellation: false,
            noise_suppression: false,
            auto_gain_control: false,
        };
        let samples = NativeAudioSource::new(unprocessed, SOUND_RATE, SOUND_CHANNELS, SOUND_QUEUE_MS);
        let sound = LocalAudioTrack::create_audio_track(SHARE_SOUND_TRACK, RtcAudioSource::Native(samples.clone()));
        Self {
            picture,
            frames,
            sound,
            samples,
        }
    }
}

/// Asks the person what to share, captures it at `quality` and sends its
/// picture and sound through `participant`; each frame goes to the track
/// and to the started share's feed. This waits for the person to pick.
///
/// # Errors
///
/// Why the screen isn't captured, or why the backend has no track of it.
pub(super) async fn start_share(
    participant: LocalParticipant,
    quality: ShareQuality,
    switch: Arc<ShareSwitch>,
) -> Result<ShareStart, ShareUnsent> {
    let tracks = ShareTracks::new();
    let feed = VideoFeed::new();
    let (report, mut ends) = unbounded_channel();
    let capture = ScreenCapture::pick(
        quality,
        captured_into(
            tracks.frames.clone(),
            feed.clone(),
            send_sound(tracks.samples.clone()),
            report,
        ),
    );
    let first = select! {
        first = ends.recv() => first,
        () = switch.turned_off() => return Ok(ShareStart::StoppedMeanwhile),
    };
    match first {
        Some(CaptureReport::Started) => {}
        Some(CaptureReport::Ended(ShareEnd::ByPerson)) => return Ok(ShareStart::NotPicked),
        Some(CaptureReport::Ended(ShareEnd::Failed(error))) => return Err(error.into()),
        None => {
            return Err(ShareError::CaptureStopped {
                text: "its queue ended".to_owned(),
            }
            .into());
        }
    }
    let picture = participant
        .publish_track(LocalTrack::Video(tracks.picture), picture_options())
        .await
        .map_err(|error| share_unsent(&error))?
        .sid();
    let sound = match participant
        .publish_track(LocalTrack::Audio(tracks.sound), sound_options())
        .await
    {
        Ok(published) => published.sid(),
        Err(error) => {
            unpublish(&participant, &[picture]).await;
            return Err(share_unsent(&error));
        }
    };
    if !switch.is_on() {
        // Stopped while its tracks were published: nothing stays sent.
        drop(capture);
        unpublish(&participant, &[picture, sound]).await;
        return Ok(ShareStart::StoppedMeanwhile);
    }
    Ok(ShareStart::Started(StartedShare {
        capture,
        ends,
        feed,
        picture,
        sound,
    }))
}

/// What a capture's events are handed to: frames go to `frames` and into
/// `feed`, sound to `sound`, and its start and end to `report`.
fn captured_into(
    frames: NativeVideoSource,
    feed: VideoFeed,
    sound: UnboundedSender<ShareSound>,
    report: UnboundedSender<CaptureReport>,
) -> impl Fn(Shared) + Send + Sync + 'static {
    move |event| match event {
        Shared::Frame(frame) => {
            frame.send_to(&frames);
            if let Some(surface) = frame.surface() {
                feed.show(surface);
            }
        }
        // The share may be gone by now.
        Shared::Sound(heard) => drop(sound.send(heard)),
        Shared::Started => drop(report.send(CaptureReport::Started)),
        Shared::Ended(end) => drop(report.send(CaptureReport::Ended(end))),
    }
}

/// Sends each stretch of sound it is handed into `samples`, in order,
/// until what hands them over is dropped. Needs a Tokio runtime.
fn send_sound(samples: NativeAudioSource) -> UnboundedSender<ShareSound> {
    let (heard, mut sounds) = unbounded_channel::<ShareSound>();
    tokio::spawn(async move {
        while let Some(sound) = sounds.recv().await {
            let Some(frame) = sound_frame(&sound) else {
                continue;
            };
            if let Err(error) = samples.capture_frame(&frame).await {
                tracing::warn!(%error, "the share's sound wasn't taken");
            }
        }
    });
    heard
}

/// `sound` as `WebRTC` takes it; `None` for sound with no channels or
/// with a frame cut short.
fn sound_frame(sound: &ShareSound) -> Option<AudioFrame<'_>> {
    let channels = usize::try_from(sound.channels).ok().filter(|channels| *channels > 0)?;
    if !sound.samples.len().is_multiple_of(channels) {
        return None;
    }
    Some(AudioFrame {
        data: sound.samples.as_slice().into(),
        sample_rate: sound.sample_rate,
        num_channels: sound.channels,
        samples_per_channel: u32::try_from(sound.samples.len().checked_div(channels)?).ok()?,
    })
}

/// How the share's picture is published: H.264 through `VideoToolbox`, one
/// layer, up to the largest choice.
fn picture_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::Screenshare,
        video_codec: VideoCodec::H264,
        video_encoding: Some(SHARE_ENCODING),
        video_encoder: VideoEncoderBackend::VideoToolbox,
        simulcast: false,
        ..TrackPublishOptions::default()
    }
}

/// How the share's sound is published: sent all the time, since silence
/// in music or a film is part of it.
fn sound_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        dtx: false,
        ..TrackPublishOptions::default()
    }
}

/// Takes `tracks` away from the backend; one it won't take away is logged.
async fn unpublish(participant: &LocalParticipant, tracks: &[TrackSid]) {
    for track in tracks {
        if let Err(error) = participant.unpublish_track(track).await {
            tracing::warn!(%error, %track, "a share's track wasn't unpublished");
        }
    }
}

/// Why the backend has no track of the share, from `LiveKit`'s `error`: a
/// backend that gave no answer is unreachable, and one that answered is
/// kept in `LiveKit`'s words.
fn share_unsent(error: &RoomError) -> ShareUnsent {
    match media_error(error) {
        MediaError::Unreachable => ShareUnsent::Unreachable,
        MediaError::Other { message }
        | MediaError::NoAudioOutput { message }
        | MediaError::NoAudioInput { message } => ShareUnsent::NotTaken { message },
        refused @ MediaError::MicrophoneRefused => ShareUnsent::NotTaken {
            message: refused.to_string(),
        },
    }
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;

    use tokio::time::timeout;

    use super::*;

    #[tokio::test]
    async fn a_switch_turned_off_ends_the_wait_for_it() {
        let switch = ShareSwitch::default();
        switch.turn_on();
        assert!(timeout(Duration::from_millis(20), switch.turned_off()).await.is_err());

        switch.turn_off();

        timeout(Duration::from_secs(5), switch.turned_off()).await.unwrap();
        assert!(!switch.is_on());
    }

    #[test]
    fn stereo_sound_is_framed_by_its_channels() {
        let sound = ShareSound {
            samples: vec![0; 1920],
            sample_rate: 48_000,
            channels: 2,
        };

        let frame = sound_frame(&sound).unwrap();

        assert_eq!(frame.samples_per_channel, 960);
        assert_eq!(frame.num_channels, 2);
        assert_eq!(frame.sample_rate, 48_000);
    }

    #[test]
    fn sound_with_a_frame_cut_short_or_no_channels_is_not_sent() {
        let cut_short = ShareSound {
            samples: vec![0; 3],
            sample_rate: 48_000,
            channels: 2,
        };
        let no_channels = ShareSound {
            samples: vec![0; 4],
            sample_rate: 48_000,
            channels: 0,
        };

        assert!(sound_frame(&cut_short).is_none());
        assert!(sound_frame(&no_channels).is_none());
    }
}
