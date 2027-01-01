//! This device's screen share on a connection.

use alloc::sync::Arc;
use core::task::{Context, Poll};
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;

use livekit::RoomError;
use livekit::options::{TrackPublishOptions, VideoCodec, VideoEncoding, audio};
use livekit::participant::LocalParticipant;
use livekit::track::{LocalAudioTrack, LocalTrack, LocalVideoTrack, TrackSource};
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::rtp_sender::VideoEncoderBackend;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use loaf_core::calls::{ShareError, ShareQuality, ShareShowing, ShareSound};
use loaf_core::ports::media_engine::ShareUnsent;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{oneshot, watch};

#[cfg(all(target_os = "linux", feature = "pipewire"))]
use super::audio::ShareSoundCapture;
use super::is_unanswered;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use crate::platform::screen_capture::SoundSource;
use crate::platform::screen_capture::{
    CaptureEnd, CaptureEvent, SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame,
};
#[cfg(target_os = "linux")]
use crate::platform::screen_capture::{ShareOutput, picks::SharePicker};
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
#[cfg(target_os = "macos")]
const HARDWARE_SIDE: u32 = 4096;

/// What encodes the share's picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PictureEncoder {
    /// H.264 through `VideoToolbox`, in hardware, which reads the
    /// capture's pixel buffer as it is.
    #[cfg(target_os = "macos")]
    Hardware,
    /// VP8 in software, for a picture larger than the hardware takes: it
    /// costs a conversion to I420 and a software encode for each frame.
    #[cfg(target_os = "macos")]
    Software,
    /// H.264 the capture encodes itself, on the GPU, at a size it takes.
    #[cfg(target_os = "linux")]
    PreEncoded,
}

impl PictureEncoder {
    /// What encodes a picture `width` by `height` pixels.
    #[cfg(target_os = "macos")]
    const fn taking(width: u32, height: u32) -> Self {
        if width <= HARDWARE_SIDE && height <= HARDWARE_SIDE {
            Self::Hardware
        } else {
            Self::Software
        }
    }

    /// What encodes a picture of any size: the capture.
    #[cfg(target_os = "linux")]
    const fn taking(_width: u32, _height: u32) -> Self {
        Self::PreEncoded
    }

    /// How a picture this encodes is published: one layer, up to the
    /// largest choice.
    fn options(self) -> TrackPublishOptions {
        let (video_codec, video_encoder) = match self {
            #[cfg(target_os = "macos")]
            Self::Hardware => (VideoCodec::H264, VideoEncoderBackend::VideoToolbox),
            #[cfg(target_os = "macos")]
            Self::Software => (VideoCodec::VP8, VideoEncoderBackend::Software),
            #[cfg(target_os = "linux")]
            Self::PreEncoded => (VideoCodec::H264, VideoEncoderBackend::PreEncoded),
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

/// How much of the share's sound the track queues, in milliseconds: none.
/// The capture hands its sound over as it is heard, 10 ms at a time, which
/// the track takes as it comes.
const SOUND_QUEUE_MS: u32 = 0;

/// Whether a share is wanted: turned off, one that is starting ends
/// without being sent.
pub(super) struct ShareSwitch {
    /// Whether a share is wanted.
    is_on: watch::Sender<bool>,
}

impl ShareSwitch {
    /// A switch that wants a share.
    pub(super) fn on() -> Self {
        Self {
            is_on: watch::Sender::new(true),
        }
    }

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
    /// The person ended it.
    ByPerson,
    /// It is no longer captured or sent.
    Unsent(ShareUnsent),
}

impl From<CaptureEnd> for ShareOver {
    fn from(end: CaptureEnd) -> Self {
        match end {
            CaptureEnd::ByPerson => Self::ByPerson,
            CaptureEnd::Failed(error) => Self::Unsent(error.into()),
        }
    }
}

/// How starting a share went, when nothing failed.
pub(super) enum ShareStart {
    /// What the person picked is captured and sent.
    Started(StartedShare),
    /// The person ended it before it was sent: picked nothing, or stopped
    /// it from the system's own controls.
    EndedByPerson,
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
    /// A picture with no frame yet. On Linux its frames arrive encoded.
    fn new() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            frames: NativeVideoSource::new(FIRST_SIZE, true),
            #[cfg(target_os = "linux")]
            frames: NativeVideoSource::new_encoded(FIRST_SIZE),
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

    /// Whether the backend is meant to have the picture: `false` before it
    /// is published and while it is published again.
    fn is_published(&self) -> bool {
        self.outgoing().published.is_some()
    }

    /// Has the picture published through `participant` encoded by
    /// `encoder`: publishes it when it isn't, and takes it away first when
    /// another encoder has it, so the others see the share end and start.
    /// Its newest frame is sent once it is published: the system takes no
    /// other frame until the content changes, and none is sent while the
    /// picture isn't published.
    async fn publish_with(&self, participant: &LocalParticipant, encoder: PictureEncoder) -> Result<(), RoomError> {
        let published = self.outgoing().published;
        if published == Some(encoder) {
            return Ok(());
        }
        if published.is_some() {
            self.outgoing().published = None;
            unpublish(participant, &[TrackSource::Screenshare]).await;
        }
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
}

/// A share that is captured and sent.
pub(super) struct StartedShare {
    /// The capture; stopping it stops the share.
    capture: ScreenCapture,
    /// The feed the share's frames go into.
    feed: VideoFeed,
    /// The picture on its way out.
    picture: Picture,
    /// Keeps the picture published with the encoder that takes it, and
    /// resolves with why the share is over; `None` once it has.
    sending: Option<BoxFuture<'static, ShareOver>>,
    /// Ends `sending` once the picture is no longer being published.
    stop: oneshot::Sender<()>,
    /// What the capture says it shows, each time that changes.
    showing: UnboundedReceiver<ShareShowing>,
    /// Unpublishes the share's tracks.
    participant: LocalParticipant,
    /// The share's sound, and whether it goes out.
    sound: Arc<Mutex<SoundOut>>,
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
        let mut sound = lock(&self.sound);
        sound.sent = quality.sound == ShareSound::Sent;
        sound.follow();
        self.mute(TrackSource::ScreenshareAudio, !sound.goes_out());
    }

    /// Pauses or resumes the share: its tracks are muted while paused, so
    /// the others see it paused. On Linux nothing is captured or encoded
    /// meanwhile.
    pub(super) fn set_paused(&self, paused: bool) {
        #[cfg(target_os = "linux")]
        self.capture.set_paused(paused);
        let mut sound = lock(&self.sound);
        sound.paused = paused;
        sound.follow();
        self.mute(TrackSource::Screenshare, paused);
        self.mute(TrackSource::ScreenshareAudio, !sound.goes_out());
    }

    /// Mutes the share's track from `source`, or unmutes it.
    fn mute(&self, source: TrackSource, muted: bool) {
        for publication in self.participant.track_publications().into_values() {
            if publication.source() == source {
                if muted {
                    publication.mute();
                } else {
                    publication.unmute();
                }
            }
        }
    }

    /// Whether the backend is meant to have the share's picture: `false`
    /// while it is published again with another encoder.
    pub(super) fn has_picture_published(&self) -> bool {
        self.picture.is_published()
    }

    /// What the capture next says it shows; `None` once it says no more.
    pub(super) fn poll_showing(&mut self, cx: &mut Context<'_>) -> Poll<Option<ShareShowing>> {
        self.showing.poll_recv(cx)
    }

    /// Resolves with why the share is over, once it is. Polling it is what
    /// keeps the picture published with the encoder that takes it.
    pub(super) fn poll_over(&mut self, cx: &mut Context<'_>) -> Poll<ShareOver> {
        let Some(sending) = &mut self.sending else {
            return Poll::Pending;
        };
        let over = core::task::ready!(sending.as_mut().poll(cx));
        self.sending = None;
        Poll::Ready(over)
    }

    /// Stops capturing, and takes the share's tracks away from the
    /// backend. Needs a Tokio runtime.
    pub(super) fn stop(self) {
        self.capture.stop();
        lock(&self.sound).stop();
        // Gone when the share is already over.
        let _already_over = self.stop.send(());
        tokio::spawn(async move {
            if let Some(sending) = self.sending {
                // A picture being published again is taken away once it is.
                sending.await;
            }
            unpublish(&self.participant, &SHARE_SOURCES).await;
        });
    }
}

/// Keeps `picture` published through `participant` with the encoder that
/// takes the size `reports` says it is captured at, and resolves with why
/// the share is over: its capture ended, the backend didn't take its
/// picture again, or `stopped` was sent or dropped.
async fn send_until_over(
    mut reports: UnboundedReceiver<CaptureReport>,
    picture: Picture,
    participant: LocalParticipant,
    mut stopped: oneshot::Receiver<()>,
) -> ShareOver {
    loop {
        let report = select! {
            report = reports.recv() => report,
            _ = &mut stopped => return ShareOver::ByPerson,
        };
        match report {
            Some(CaptureReport::Resized(encoder)) => {
                if let Err(error) = picture.publish_with(&participant, encoder).await {
                    return ShareOver::Unsent(share_unsent(&error));
                }
            }
            Some(CaptureReport::Ended(end)) => return end.into(),
            None => return ShareOver::Unsent(ShareError::CaptureLost.into()),
        }
    }
}

/// What a capture tells the connection.
enum CaptureReport {
    /// The content is captured, from here on at a size this encodes.
    Resized(PictureEncoder),
    /// The capture is over.
    Ended(CaptureEnd),
}

/// Where the share's sound goes to be sent.
#[derive(Clone)]
struct SoundTrack(NativeAudioSource);

impl SoundTrack {
    /// Sends `samples`, 10 ms of interleaved sound at [`SOUND_RATE`] in
    /// [`SOUND_CHANNELS`] channels. Sound the track doesn't take is logged.
    fn send(&self, samples: &[i16]) {
        let frames = u32::try_from(samples.len())
            .ok()
            .and_then(|samples| samples.checked_div(SOUND_CHANNELS));
        let Some(samples_per_channel) = frames else {
            return;
        };
        let frame = AudioFrame {
            data: samples.into(),
            sample_rate: SOUND_RATE,
            num_channels: SOUND_CHANNELS,
            samples_per_channel,
        };
        // A source with no queue takes the frame before it returns, so
        // this is over at its first poll.
        if let Some(Err(error)) = self.0.capture_frame(&frame).now_or_never() {
            tracing::warn!(%error, "the share's sound wasn't taken");
        }
    }
}

/// The share's sound on its way out: whether it goes, and on Linux what
/// captures it.
struct SoundOut {
    /// Where it goes to be sent.
    #[cfg_attr(
        not(all(target_os = "linux", feature = "pipewire")),
        expect(dead_code, reason = "only `PipeWire` captures sound here")
    )]
    track: SoundTrack,
    /// Whether the person wants it sent.
    sent: bool,
    /// Whether the share is paused.
    paused: bool,
    /// Whose sound it is, once the capture said.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    source: Option<SoundSource>,
    /// Captures it while it goes out.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    capture: Option<ShareSoundCapture>,
}

impl SoundOut {
    /// Sound for `track`, sent as `quality` says, not paused.
    fn new(track: SoundTrack, quality: ShareQuality) -> Self {
        Self {
            track,
            sent: quality.sound == ShareSound::Sent,
            paused: false,
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            source: None,
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            capture: None,
        }
    }

    /// Whether it goes out: wanted, and the share not paused.
    const fn goes_out(&self) -> bool {
        self.sent && !self.paused
    }

    /// Takes `source`'s sound from here on; the same source again changes
    /// nothing, so links cut by hand stay cut.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn take_from(&mut self, source: SoundSource) {
        if self.source == Some(source) {
            return;
        }
        self.source = Some(source);
        if let Some(capture) = &self.capture {
            capture.take_from(source);
        }
        self.follow();
    }

    /// Captures while it goes out and its source is known, and stops
    /// otherwise. A capture that won't start is logged: the picture goes
    /// on without sound.
    #[cfg_attr(
        not(all(target_os = "linux", feature = "pipewire")),
        expect(clippy::unused_self, reason = "only `PipeWire` captures the share's sound")
    )]
    fn follow(&mut self) {
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        match (self.goes_out(), self.source, self.capture.is_some()) {
            (true, Some(source), false) => {
                let track = self.track.clone();
                match ShareSoundCapture::start(source, move |samples| track.send(samples)) {
                    Ok(capture) => self.capture = Some(capture),
                    Err(error) => tracing::warn!(%error, "the share's sound isn't captured"),
                }
            }
            (false, _, true) => self.capture = None,
            _ => {}
        }
    }

    /// Stops capturing it.
    fn stop(&mut self) {
        self.sent = false;
        self.follow();
    }
}

/// `sound`; a lock poisoned by a panic still holds it.
fn lock(sound: &Mutex<SoundOut>) -> MutexGuard<'_, SoundOut> {
    sound.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The share's sound: its track, and where the sound goes to be sent.
fn make_sound() -> (LocalAudioTrack, SoundTrack) {
    // The sound is sent as it is: it is no voice to clean up.
    let unprocessed = AudioSourceOptions {
        echo_cancellation: false,
        noise_suppression: false,
        auto_gain_control: false,
    };
    let samples = NativeAudioSource::new(unprocessed, SOUND_RATE, SOUND_CHANNELS, SOUND_QUEUE_MS);
    let track = LocalAudioTrack::create_audio_track(SHARE_SOUND_TRACK, RtcAudioSource::Native(samples.clone()));
    (track, SoundTrack(samples))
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
    #[cfg(target_os = "linux")] picker: SharePicker,
) -> Result<ShareStart, ShareUnsent> {
    let picture = Picture::new();
    let (sound_track, track) = make_sound();
    let sound = Arc::new(Mutex::new(SoundOut::new(track.clone(), quality)));
    let feed = VideoFeed::new();
    let (report, mut reports) = unbounded_channel();
    let (show, showing) = unbounded_channel();
    let events = route_events(
        picture.clone(),
        feed.clone(),
        track,
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        Arc::clone(&sound),
        Reports {
            capture: report,
            showing: show,
        },
    );
    #[cfg(target_os = "macos")]
    let capture = ScreenCapture::pick(quality, events);
    #[cfg(target_os = "linux")]
    let capture = ScreenCapture::pick(
        quality,
        ShareOutput {
            frames: picture.frames.clone(),
            feed: feed.clone(),
        },
        picker,
        events,
    );
    // The size the pick is captured at says which encoder takes it.
    let first = select! {
        first = reports.recv() => first,
        () = switch.turned_off() => return Ok(ShareStart::StoppedMeanwhile),
    };
    let encoder = match first {
        Some(CaptureReport::Resized(encoder)) => encoder,
        Some(CaptureReport::Ended(CaptureEnd::ByPerson)) => return Ok(ShareStart::EndedByPerson),
        Some(CaptureReport::Ended(CaptureEnd::Failed(error))) => return Err(error.into()),
        None => return Err(ShareError::CaptureLost.into()),
    };
    picture
        .publish_with(&participant, encoder)
        .await
        .map_err(|error| share_unsent(&error))?;
    match participant
        .publish_track(LocalTrack::Audio(sound_track), sound_options())
        .await
    {
        Ok(publication) if !lock(&sound).goes_out() => publication.mute(),
        Ok(_) => {}
        Err(error) => {
            unpublish(&participant, &SHARE_SOURCES).await;
            return Err(share_unsent(&error));
        }
    }
    if !switch.is_on() {
        // Stopped while its tracks were published: nothing stays sent.
        capture.stop();
        unpublish(&participant, &SHARE_SOURCES).await;
        return Ok(ShareStart::StoppedMeanwhile);
    }
    let (stop, stopped) = oneshot::channel();
    let sending = send_until_over(reports, picture.clone(), participant.clone(), stopped);
    Ok(ShareStart::Started(StartedShare {
        capture,
        feed,
        picture,
        sending: Some(sending.boxed()),
        stop,
        showing,
        participant,
        sound,
    }))
}

/// Where a capture's reports go.
struct Reports {
    /// What encodes its size, and its end.
    capture: UnboundedSender<CaptureReport>,
    /// What it shows.
    showing: UnboundedSender<ShareShowing>,
}

/// Routes a capture's events: frames go to `picture` and into `feed`,
/// sound to `track`, whose sound it is to `sound`, and the rest to
/// `reports`.
fn route_events(
    picture: Picture,
    feed: VideoFeed,
    track: SoundTrack,
    #[cfg(all(target_os = "linux", feature = "pipewire"))] sound: Arc<Mutex<SoundOut>>,
    reports: Reports,
) -> impl for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync + 'static {
    move |event| match event {
        CaptureEvent::Frame(frame) => {
            if let Some(surface) = frame.surface() {
                feed.show(surface);
            }
            picture.send(frame);
        }
        CaptureEvent::Sound(samples) => track.send(samples),
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        CaptureEvent::SoundFrom(source) => lock(&sound).take_from(source),
        #[cfg(all(target_os = "linux", not(feature = "pipewire")))]
        CaptureEvent::SoundFrom(_) => {}
        CaptureEvent::Sized { width, height } => {
            let encoder = PictureEncoder::taking(width, height);
            // Frames the published encoder doesn't take wait for the next.
            picture.encode_with(encoder);
            // The share may be gone by now.
            drop(reports.capture.send(CaptureReport::Resized(encoder)));
        }
        // The share may be gone by now.
        CaptureEvent::Showing(showing) => drop(reports.showing.send(showing)),
        CaptureEvent::Ended(end) => drop(reports.capture.send(CaptureReport::Ended(end))),
    }
}

/// How the share's sound is published: at up to 128 kbps for its two
/// channels, and sent all the time, since silence in music or a film is
/// part of it.
fn sound_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        audio_encoding: Some(audio::MUSIC_HIGH_QUALITY_STEREO.encoding),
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
    if is_unanswered(error) {
        ShareUnsent::Unreachable
    } else {
        ShareUnsent::NotTaken {
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;

    use tokio::time::timeout;

    use super::*;

    #[tokio::test]
    async fn a_switch_turned_off_ends_the_wait_for_it() {
        let switch = ShareSwitch::on();
        assert!(timeout(Duration::from_millis(20), switch.turned_off()).await.is_err());

        switch.turn_off();

        timeout(Duration::from_secs(5), switch.turned_off()).await.unwrap();
        assert!(!switch.is_on());
    }

    #[cfg(target_os = "macos")]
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

    #[cfg(target_os = "macos")]
    #[test]
    fn a_picture_longer_than_4096_on_a_side_is_encoded_in_software() {
        assert_eq!(PictureEncoder::taking(4096, 2560), PictureEncoder::Hardware);
        assert_eq!(PictureEncoder::taking(2304, 4096), PictureEncoder::Hardware);
        assert_eq!(PictureEncoder::taking(4098, 1000), PictureEncoder::Software);
        assert_eq!(PictureEncoder::taking(5120, 2880), PictureEncoder::Software);
        assert_eq!(PictureEncoder::taking(2304, 4098), PictureEncoder::Software);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_size_the_capture_reports_says_which_encoder_takes_it() {
        let (report, mut reports) = unbounded_channel();
        let (showing, _) = unbounded_channel();
        let events = route_events(
            Picture::new(),
            VideoFeed::new(),
            make_sound().1,
            Reports {
                capture: report,
                showing,
            },
        );

        events(CaptureEvent::Sized {
            width: 5120,
            height: 2880,
        });

        assert!(matches!(
            reports.recv().await,
            Some(CaptureReport::Resized(PictureEncoder::Software))
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_share_is_sent_as_one_layer_of_h264_the_capture_encoded() {
        let options = PictureEncoder::taking(5120, 2880).options();

        assert_eq!(options.source, TrackSource::Screenshare);
        assert_eq!(options.video_codec, VideoCodec::H264);
        assert_eq!(options.video_encoder, VideoEncoderBackend::PreEncoded);
        assert!(!options.simulcast);
    }
}
