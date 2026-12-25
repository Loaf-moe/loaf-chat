//! This device's screen share on a connection.

use alloc::sync::Arc;
use core::task::{Context, Poll};
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;

use livekit::RoomError;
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
use crate::messages;
use crate::platform::screen_capture::{CaptureEvent, ScreenCapture, ScreenFrame, ShareEnd, ShareSound};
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

/// The sources of a share's tracks.
const SHARE_SOURCES: [TrackSource; 2] = [TrackSource::Screenshare, TrackSource::ScreenshareAudio];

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

/// The share's picture on its way out: where its frames go to be sent, and
/// what is known of them.
#[derive(Clone)]
struct Picture {
    /// Where the frames go to be sent.
    frames: NativeVideoSource,
    /// The newest frame and what encodes it.
    outgoing: Arc<Mutex<OutgoingFrames>>,
}

/// The newest frame of a picture, and whether the encoder the picture is
/// published with takes the frames now captured.
#[derive(Default)]
struct OutgoingFrames {
    /// The newest frame.
    newest: Option<ScreenFrame>,
    /// What encodes the frames now captured, once the capture said.
    needed: Option<PictureEncoder>,
    /// What the picture is published with, while it is.
    published: Option<PictureEncoder>,
}

impl OutgoingFrames {
    /// Whether the frames now captured are sent: the picture is published
    /// with the encoder that takes them.
    fn are_sent(&self) -> bool {
        self.published.is_some() && self.published == self.needed
    }
}

impl Picture {
    /// A picture with no frame yet.
    fn new() -> Self {
        Self {
            frames: NativeVideoSource::new(FIRST_SIZE, true),
            outgoing: Arc::default(),
        }
    }

    /// Keeps `frame` as the newest, and sends it when the picture is
    /// published with the encoder that takes it.
    fn send(&self, frame: ScreenFrame) {
        let mut outgoing = self.outgoing();
        if outgoing.are_sent() {
            frame.send_to(&self.frames);
        }
        outgoing.newest = Some(frame);
    }

    /// Takes the frames captured from here on as ones `encoder` encodes.
    fn encode_with(&self, encoder: PictureEncoder) {
        self.outgoing().needed = Some(encoder);
    }

    /// What is known of the frames; a lock poisoned by a panic still holds it.
    fn outgoing(&self) -> MutexGuard<'_, OutgoingFrames> {
        self.outgoing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes the picture through `participant`, encoded by `encoder`,
    /// and sends its newest frame: the system takes no other frame until
    /// the content changes, and none was sent while it wasn't published.
    async fn publish(&self, participant: &LocalParticipant, encoder: PictureEncoder) -> Result<(), RoomError> {
        let track = LocalVideoTrack::create_video_track(SHARE_TRACK, RtcVideoSource::Native(self.frames.clone()));
        participant
            .publish_track(LocalTrack::Video(track), encoder.options())
            .await?;
        let mut outgoing = self.outgoing();
        outgoing.published = Some(encoder);
        if let (true, Some(frame)) = (outgoing.are_sent(), outgoing.newest.as_ref()) {
            frame.send_to(&self.frames);
        }
        Ok(())
    }

    /// Takes the picture away from the backend; frames are kept, not sent,
    /// until it is published again.
    async fn unpublish(&self, participant: &LocalParticipant) {
        self.outgoing().published = None;
        unpublish(participant, &[TrackSource::Screenshare]).await;
    }
}

/// A share that is captured and sent.
pub(super) struct StartedShare {
    /// The capture; dropping it stops the share.
    capture: ScreenCapture,
    /// Gets what the capture reports.
    reports: UnboundedReceiver<CaptureReport>,
    /// The feed the share's frames go into.
    feed: VideoFeed,
    /// The picture on its way out.
    picture: Picture,
    /// What encodes the frames now captured.
    needed: PictureEncoder,
    /// The picture as the backend has it.
    sent: SentPicture,
    /// Publishes and unpublishes the share's tracks.
    participant: LocalParticipant,
}

/// The share's picture as the backend has it.
enum SentPicture {
    /// Published, encoded by this.
    Published(PictureEncoder),
    /// Being published again with another encoder.
    Republishing(BoxFuture<'static, Result<PictureEncoder, RoomError>>),
    /// The backend didn't take it again: the share is over.
    Lost,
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

    /// Whether the picture is being published again, so the backend has
    /// none of it for the moment.
    pub(super) const fn is_republishing(&self) -> bool {
        matches!(self.sent, SentPicture::Republishing(_))
    }

    /// Resolves with why the share is over, once it is: its capture ended
    /// (one that ended without saying why has lost its queue), or the
    /// backend didn't take its picture again. Meanwhile, a picture whose
    /// size moved to the other encoder is published again with it: the
    /// others see the share end and start.
    pub(super) fn poll_over(&mut self, cx: &mut Context<'_>) -> Poll<ShareOver> {
        loop {
            match self.reports.poll_recv(cx) {
                Poll::Ready(Some(CaptureReport::Encoded(encoder))) => self.needed = encoder,
                Poll::Ready(Some(CaptureReport::Ended(end))) => return Poll::Ready(end.into()),
                Poll::Ready(None) => return Poll::Ready(ShareOver::Unsent(describe_lost_queue().into())),
                Poll::Pending => break,
            }
        }
        loop {
            match &mut self.sent {
                SentPicture::Published(encoder) if *encoder != self.needed => {
                    let republishing = republish(self.participant.clone(), self.picture.clone(), self.needed);
                    self.sent = SentPicture::Republishing(republishing.boxed());
                }
                SentPicture::Republishing(republishing) => match republishing.as_mut().poll(cx) {
                    Poll::Ready(Ok(encoder)) => self.sent = SentPicture::Published(encoder),
                    Poll::Ready(Err(error)) => {
                        self.sent = SentPicture::Lost;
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
            if let SentPicture::Republishing(republishing) = self.sent {
                // The picture being published is taken away once it is.
                drop(republishing.await);
            }
            unpublish(&self.participant, &SHARE_SOURCES).await;
        });
    }
}

/// Takes the share's picture away from the backend and publishes
/// `picture` again through `participant`, encoded by `encoder`.
async fn republish(
    participant: LocalParticipant,
    picture: Picture,
    encoder: PictureEncoder,
) -> Result<PictureEncoder, RoomError> {
    picture.unpublish(&participant).await;
    picture.publish(&participant, encoder).await?;
    Ok(encoder)
}

/// The error of a capture that ended without saying why.
fn describe_lost_queue() -> ShareError {
    ShareError::CaptureStopped {
        text: messages::QUEUE_ENDED.to_owned(),
    }
}

/// What a capture tells the connection.
enum CaptureReport {
    /// The content is captured, from here on at a size this encodes.
    Encoded(PictureEncoder),
    /// The capture is over.
    Ended(ShareEnd),
}

/// The share's sound: its track, and where the sound goes to be sent.
/// Needs a Tokio runtime.
fn make_sound() -> (LocalAudioTrack, NativeAudioSource) {
    // The sound is sent as it is: it is no voice to clean up.
    let unprocessed = AudioSourceOptions {
        echo_cancellation: false,
        noise_suppression: false,
        auto_gain_control: false,
    };
    let samples = NativeAudioSource::new(unprocessed, SOUND_RATE, SOUND_CHANNELS, SOUND_QUEUE_MS);
    let sound = LocalAudioTrack::create_audio_track(SHARE_SOUND_TRACK, RtcAudioSource::Native(samples.clone()));
    (sound, samples)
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
    let picture = Picture::new();
    let (sound, samples) = make_sound();
    let feed = VideoFeed::new();
    let (report, mut reports) = unbounded_channel();
    let capture = ScreenCapture::pick(
        quality,
        route_events(picture.clone(), feed.clone(), send_sound(samples), report),
    );
    // The size the pick is captured at says which encoder takes it.
    let first = select! {
        first = wait_for_encoder(&mut reports) => first,
        () = switch.turned_off() => return Ok(ShareStart::StoppedMeanwhile),
    };
    let encoder = match first {
        Ok(encoder) => encoder,
        Err(ShareEnd::ByPerson) => return Ok(ShareStart::NotPicked),
        Err(ShareEnd::Failed(error)) => return Err(error.into()),
    };
    picture
        .publish(&participant, encoder)
        .await
        .map_err(|error| share_unsent(&error))?;
    if let Err(error) = participant
        .publish_track(LocalTrack::Audio(sound), sound_options())
        .await
    {
        unpublish(&participant, &SHARE_SOURCES).await;
        return Err(share_unsent(&error));
    }
    if !switch.is_on() {
        // Stopped while its tracks were published: nothing stays sent.
        drop(capture);
        unpublish(&participant, &SHARE_SOURCES).await;
        return Ok(ShareStart::StoppedMeanwhile);
    }
    Ok(ShareStart::Started(StartedShare {
        capture,
        reports,
        feed,
        picture,
        needed: encoder,
        sent: SentPicture::Published(encoder),
        participant,
    }))
}

/// Waits until the capture says what encodes its content.
///
/// # Errors
///
/// How the capture ended before that: a capture that ended without saying
/// why has lost its queue.
async fn wait_for_encoder(reports: &mut UnboundedReceiver<CaptureReport>) -> Result<PictureEncoder, ShareEnd> {
    match reports.recv().await {
        Some(CaptureReport::Encoded(encoder)) => Ok(encoder),
        Some(CaptureReport::Ended(end)) => Err(end),
        None => Err(ShareEnd::Failed(describe_lost_queue())),
    }
}

/// Routes a capture's events: frames go to `picture` and into `feed`,
/// sound to `sound`, and what encodes its size and its end to `report`.
fn route_events(
    picture: Picture,
    feed: VideoFeed,
    sound: UnboundedSender<ShareSound>,
    report: UnboundedSender<CaptureReport>,
) -> impl Fn(CaptureEvent) + Send + Sync + 'static {
    move |event| match event {
        CaptureEvent::Frame(frame) => {
            if let Some(surface) = frame.surface() {
                feed.show(surface);
            }
            picture.send(frame);
        }
        // The share may be gone by now.
        CaptureEvent::Sound(heard) => drop(sound.send(heard)),
        CaptureEvent::Sized { width, height } => {
            let encoder = PictureEncoder::taking(width, height);
            // Frames no longer fit for the published encoder wait for the next.
            picture.encode_with(encoder);
            drop(report.send(CaptureReport::Encoded(encoder)));
        }
        CaptureEvent::Ended(end) => drop(report.send(CaptureReport::Ended(end))),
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

/// Takes this device's tracks from `sources` away from the backend, as
/// the backend has them now: a reconnect publishes tracks again under new
/// names. One it won't take away is logged.
async fn unpublish(participant: &LocalParticipant, sources: &[TrackSource]) {
    let tracks = participant
        .track_publications()
        .into_iter()
        .filter(|(_, publication)| sources.contains(&publication.source()))
        .map(|(track, _)| track);
    for track in tracks.collect::<Vec<_>>() {
        if let Err(error) = participant.unpublish_track(&track).await {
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
    fn frames_are_sent_only_while_the_published_encoder_takes_them() {
        let mut outgoing = OutgoingFrames::default();
        assert!(!outgoing.are_sent());

        outgoing.needed = Some(PictureEncoder::Hardware);
        assert!(!outgoing.are_sent());

        outgoing.published = Some(PictureEncoder::Hardware);
        assert!(outgoing.are_sent());

        // The content grew past what the hardware encodes.
        outgoing.needed = Some(PictureEncoder::Software);
        assert!(!outgoing.are_sent());

        outgoing.published = Some(PictureEncoder::Software);
        assert!(outgoing.are_sent());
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
    async fn the_size_first_captured_says_which_encoder_publishes_the_picture() {
        let (report, mut reports) = unbounded_channel();
        let events = route_events(Picture::new(), VideoFeed::new(), unbounded_channel().0, report);

        events(CaptureEvent::Sized {
            width: 5120,
            height: 2880,
        });

        assert_eq!(
            wait_for_encoder(&mut reports).await.ok(),
            Some(PictureEncoder::Software)
        );
    }

    #[tokio::test]
    async fn a_capture_that_ends_before_it_captures_gives_how_it_ended() {
        let (report, mut reports) = unbounded_channel();
        let events = route_events(Picture::new(), VideoFeed::new(), unbounded_channel().0, report);
        events(CaptureEvent::Ended(ShareEnd::ByPerson));
        assert!(matches!(wait_for_encoder(&mut reports).await, Err(ShareEnd::ByPerson)));

        drop(events);
        assert!(matches!(
            wait_for_encoder(&mut reports).await,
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
