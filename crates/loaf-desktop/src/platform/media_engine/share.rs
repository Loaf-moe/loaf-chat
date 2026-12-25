//! This device's screen share on a connection.

use alloc::sync::Arc;
use core::task::{Context, Poll};
use std::sync::{Mutex, PoisonError};

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;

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

/// The longest side, in pixels, `VideoToolbox` encodes as H.264 in
/// hardware: on an M2 Max under macOS 27 it takes 4096 by 2560 and 2304
/// by 4096 and makes no encoder for 4098 by 1000.
const HARDWARE_SIDE: u32 = 4096;

/// What encodes the share's picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PictureEncoder {
    /// H.264 through `VideoToolbox`, in hardware, which reads the
    /// capture's pixel buffer as it is.
    Hardware,
    /// VP8 in software, for a picture larger than the hardware takes: it
    /// costs a conversion to I420 and a software encode for each frame.
    Software,
}

impl PictureEncoder {
    /// What encodes a picture `width` by `height` pixels.
    const fn taking(width: u32, height: u32) -> Self {
        if width <= HARDWARE_SIDE && height <= HARDWARE_SIDE {
            Self::Hardware
        } else {
            Self::Software
        }
    }

    /// How a picture this encodes is published: one layer, up to the
    /// largest choice.
    fn options(self) -> TrackPublishOptions {
        let (video_codec, video_encoder) = match self {
            Self::Hardware => (VideoCodec::H264, VideoEncoderBackend::VideoToolbox),
            Self::Software => (VideoCodec::VP8, VideoEncoderBackend::Software),
        };
        TrackPublishOptions {
            source: TrackSource::Screenshare,
            video_codec,
            video_encoding: Some(SHARE_ENCODING),
            video_encoder,
            simulcast: false,
            ..TrackPublishOptions::default()
        }
    }
}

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

/// Why a started share is over.
pub(super) enum ShareOver {
    /// The person ended it from outside the app.
    ByPerson,
    /// It is no longer captured or sent.
    Unsent(ShareUnsent),
}

impl From<ShareEnd> for ShareOver {
    fn from(end: ShareEnd) -> Self {
        match end {
            ShareEnd::ByPerson => Self::ByPerson,
            ShareEnd::Failed(error) => Self::Unsent(error.into()),
        }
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
    /// Where the frames go to be sent.
    frames: NativeVideoSource,
    /// What encodes the frames now captured.
    needed: PictureEncoder,
    /// The picture as the backend has it.
    picture: SentPicture,
    /// The published sound.
    sound: TrackSid,
    /// Publishes and unpublishes the share's tracks.
    participant: LocalParticipant,
}

/// The share's picture as the backend has it.
enum SentPicture {
    /// Published.
    Published(PublishedPicture),
    /// Being published again with another encoder.
    Republishing(BoxFuture<'static, Result<PublishedPicture, RoomError>>),
    /// The backend didn't take it again: the share is over.
    Lost,
}

/// A published picture.
#[derive(Clone)]
struct PublishedPicture {
    /// The track the backend knows it by.
    track: TrackSid,
    /// What encodes it.
    encoder: PictureEncoder,
}

impl PublishedPicture {
    /// Publishes the picture in `frames` through `participant`, encoded by
    /// `encoder`.
    async fn publish(
        participant: &LocalParticipant,
        frames: &NativeVideoSource,
        encoder: PictureEncoder,
    ) -> Result<Self, RoomError> {
        let picture = LocalVideoTrack::create_video_track(SHARE_TRACK, RtcVideoSource::Native(frames.clone()));
        let published = participant
            .publish_track(LocalTrack::Video(picture), encoder.options())
            .await?;
        Ok(Self {
            track: published.sid(),
            encoder,
        })
    }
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

    /// Resolves with why the share is over, once it is: its capture ended
    /// (one that ended without saying why has lost its queue), or the
    /// backend didn't take its picture again. Meanwhile, a picture whose
    /// size moved to the other encoder is published again with it: the
    /// others see the share end and start.
    pub(super) fn poll_over(&mut self, cx: &mut Context<'_>) -> Poll<ShareOver> {
        loop {
            match self.ends.poll_recv(cx) {
                Poll::Ready(Some(CaptureReport::Started)) => {}
                Poll::Ready(Some(CaptureReport::Encoded(encoder))) => self.needed = encoder,
                Poll::Ready(Some(CaptureReport::Ended(end))) => return Poll::Ready(end.into()),
                Poll::Ready(None) => return Poll::Ready(ShareOver::Unsent(lost_queue().into())),
                Poll::Pending => break,
            }
        }
        loop {
            match &mut self.picture {
                SentPicture::Published(published) if published.encoder != self.needed => {
                    let republishing = republish(
                        self.participant.clone(),
                        self.frames.clone(),
                        published.track.clone(),
                        self.needed,
                    );
                    self.picture = SentPicture::Republishing(republishing.boxed());
                }
                SentPicture::Republishing(republishing) => match republishing.as_mut().poll(cx) {
                    Poll::Ready(Ok(published)) => self.picture = SentPicture::Published(published),
                    Poll::Ready(Err(error)) => {
                        self.picture = SentPicture::Lost;
                        return Poll::Ready(ShareOver::Unsent(share_unsent(&error)));
                    }
                    Poll::Pending => return Poll::Pending,
                },
                SentPicture::Published(_) | SentPicture::Lost => return Poll::Pending,
            }
        }
    }

    /// Stops capturing, and takes the share's tracks away from the
    /// backend. Needs a Tokio runtime.
    pub(super) fn stop(self) {
        drop(self.capture);
        tokio::spawn(async move {
            let picture = match self.picture {
                SentPicture::Published(published) => Some(published.track),
                // The picture being published is taken away once it is.
                SentPicture::Republishing(republishing) => republishing.await.ok().map(|published| published.track),
                SentPicture::Lost => None,
            };
            let tracks: Vec<TrackSid> = picture.into_iter().chain([self.sound]).collect();
            unpublish(&self.participant, &tracks).await;
        });
    }
}

/// Takes the picture `old` away from the backend and publishes the one in
/// `frames` again through `participant`, encoded by `encoder`.
async fn republish(
    participant: LocalParticipant,
    frames: NativeVideoSource,
    old: TrackSid,
    encoder: PictureEncoder,
) -> Result<PublishedPicture, RoomError> {
    unpublish(&participant, &[old]).await;
    PublishedPicture::publish(&participant, &frames, encoder).await
}

/// The error of a capture that ended without saying why.
fn lost_queue() -> ShareError {
    ShareError::CaptureStopped {
        text: "its queue ended".to_owned(),
    }
}

/// What a capture tells the connection.
enum CaptureReport {
    /// The first pick is captured.
    Started,
    /// The frames from here on are of a size this encodes.
    Encoded(PictureEncoder),
    /// The capture is over.
    Ended(ShareEnd),
}

/// The share's sources, which its frames and sound go into, and its
/// sound's track.
struct ShareTracks {
    /// Where the frames go to be sent.
    frames: NativeVideoSource,
    /// The sound's track.
    sound: LocalAudioTrack,
    /// Where the sound goes to be sent.
    samples: NativeAudioSource,
}

impl ShareTracks {
    /// Sources with nothing in them yet. Needs a Tokio runtime.
    fn new() -> Self {
        let frames = NativeVideoSource::new(FIRST_SIZE, true);
        // The sound is sent as it is: it is no voice to clean up.
        let unprocessed = AudioSourceOptions {
            echo_cancellation: false,
            noise_suppression: false,
            auto_gain_control: false,
        };
        let samples = NativeAudioSource::new(unprocessed, SOUND_RATE, SOUND_CHANNELS, SOUND_QUEUE_MS);
        let sound = LocalAudioTrack::create_audio_track(SHARE_SOUND_TRACK, RtcAudioSource::Native(samples.clone()));
        Self { frames, sound, samples }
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
    // The first frame says which encoder takes the picture.
    let first = select! {
        first = first_frames_encoder(&mut ends) => first,
        () = switch.turned_off() => return Ok(ShareStart::StoppedMeanwhile),
    };
    let encoder = match first {
        Ok(encoder) => encoder,
        Err(ShareEnd::ByPerson) => return Ok(ShareStart::NotPicked),
        Err(ShareEnd::Failed(error)) => return Err(error.into()),
    };
    let picture = PublishedPicture::publish(&participant, &tracks.frames, encoder)
        .await
        .map_err(|error| share_unsent(&error))?;
    let sound = match participant
        .publish_track(LocalTrack::Audio(tracks.sound), sound_options())
        .await
    {
        Ok(published) => published.sid(),
        Err(error) => {
            unpublish(&participant, &[picture.track]).await;
            return Err(share_unsent(&error));
        }
    };
    if !switch.is_on() {
        // Stopped while its tracks were published: nothing stays sent.
        drop(capture);
        unpublish(&participant, &[picture.track, sound]).await;
        return Ok(ShareStart::StoppedMeanwhile);
    }
    Ok(ShareStart::Started(StartedShare {
        capture,
        ends,
        feed,
        frames: tracks.frames,
        needed: encoder,
        picture: SentPicture::Published(picture),
        sound,
        participant,
    }))
}

/// Waits for the capture's first frame and gives what encodes it.
///
/// # Errors
///
/// How the capture ended before its first frame: a capture that ended
/// without saying why has lost its queue.
async fn first_frames_encoder(ends: &mut UnboundedReceiver<CaptureReport>) -> Result<PictureEncoder, ShareEnd> {
    loop {
        match ends.recv().await {
            Some(CaptureReport::Started) => {}
            Some(CaptureReport::Encoded(encoder)) => return Ok(encoder),
            Some(CaptureReport::Ended(end)) => return Err(end),
            None => return Err(ShareEnd::Failed(lost_queue())),
        }
    }
}

/// What a capture's events are handed to: frames go to `frames` and into
/// `feed`, sound to `sound`, and its start, its end and each change of
/// what encodes its frames to `report`.
fn captured_into(
    frames: NativeVideoSource,
    feed: VideoFeed,
    sound: UnboundedSender<ShareSound>,
    report: UnboundedSender<CaptureReport>,
) -> impl Fn(Shared) + Send + Sync + 'static {
    let last_needed = Mutex::new(None);
    move |event| match event {
        Shared::Frame(frame) => {
            let encoder = PictureEncoder::taking(frame.width(), frame.height());
            // A lock poisoned by a panic still holds the last encoder.
            let last = last_needed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .replace(encoder);
            if last != Some(encoder) {
                // The share may be gone by now.
                drop(report.send(CaptureReport::Encoded(encoder)));
            }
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
    fn a_picture_longer_than_4096_on_a_side_is_encoded_in_software() {
        assert_eq!(PictureEncoder::taking(4096, 2560), PictureEncoder::Hardware);
        assert_eq!(PictureEncoder::taking(2304, 4096), PictureEncoder::Hardware);
        assert_eq!(PictureEncoder::taking(4098, 1000), PictureEncoder::Software);
        assert_eq!(PictureEncoder::taking(5120, 2880), PictureEncoder::Software);
        assert_eq!(PictureEncoder::taking(2304, 4098), PictureEncoder::Software);
    }

    #[tokio::test]
    async fn the_first_frame_says_which_encoder_publishes_the_picture() {
        let (report, mut ends) = unbounded_channel();
        report.send(CaptureReport::Started).unwrap();
        report.send(CaptureReport::Encoded(PictureEncoder::Software)).unwrap();

        let first = first_frames_encoder(&mut ends).await;

        assert_eq!(first.ok(), Some(PictureEncoder::Software));
    }

    #[tokio::test]
    async fn a_capture_that_ends_before_its_first_frame_gives_how_it_ended() {
        let (report, mut ends) = unbounded_channel();
        report.send(CaptureReport::Started).unwrap();
        report.send(CaptureReport::Ended(ShareEnd::ByPerson)).unwrap();
        assert!(matches!(first_frames_encoder(&mut ends).await, Err(ShareEnd::ByPerson)));

        drop(report);
        assert!(matches!(
            first_frames_encoder(&mut ends).await,
            Err(ShareEnd::Failed(ShareError::CaptureStopped { text: _ }))
        ));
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
