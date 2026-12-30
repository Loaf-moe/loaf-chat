//! The share's picture on macOS: frames go to `LiveKit` as the capture's
//! pixel buffers, and `LiveKit` encodes them.

use alloc::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::FutureExt as _;
use livekit::RoomError;
use livekit::options::{TrackPublishOptions, VideoCodec};
use livekit::participant::LocalParticipant;
use livekit::track::{LocalTrack, LocalVideoTrack, TrackSource};
use livekit::webrtc::rtp_sender::VideoEncoderBackend;
use livekit::webrtc::video_source::RtcVideoSource;
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{ShareError, ShareQuality};
use loaf_core::ports::media_engine::ShareUnsent;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use super::{
    FIRST_SIZE, SHARE_ENCODING, SHARE_SOURCES, SHARE_TRACK, ShareOver, ShareSound, ShareStart, ShareSwitch,
    StartedShare, make_sound, share_unsent, sound_options, unpublish,
};
use crate::platform::screen_capture::{CaptureEnd, CaptureEvent, ScreenCapture, ScreenFrame};
use crate::ui::video::VideoFeed;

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

/// The share's picture on its way out: where its frames go to be sent, and
/// what is known of them.
#[derive(Clone)]
pub(super) struct Picture {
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

    /// Whether the backend is meant to have the picture: `false` before it
    /// is published and while it is published again.
    pub(super) fn is_published(&self) -> bool {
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

/// Asks the person what to share, captures it at `quality` and sends its
/// picture and sound through `participant`; each frame goes to the track
/// and to the started share's feed. This waits for the person to pick.
///
/// # Errors
///
/// Why the screen isn't captured, or why the backend has no track of it.
pub(in crate::platform::media_engine) async fn start_share(
    participant: LocalParticipant,
    quality: ShareQuality,
    switch: Arc<ShareSwitch>,
) -> Result<ShareStart, ShareUnsent> {
    let picture = Picture::new();
    let (sound_track, sound) = make_sound();
    let feed = VideoFeed::new();
    let (report, mut reports) = unbounded_channel();
    let capture = ScreenCapture::pick(quality, route_events(picture.clone(), feed.clone(), sound, report));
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
    if let Err(error) = participant
        .publish_track(LocalTrack::Audio(sound_track), sound_options())
        .await
    {
        unpublish(&participant, &SHARE_SOURCES).await;
        return Err(share_unsent(&error));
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
        participant,
    }))
}

/// Routes a capture's events: frames go to `picture` and into `feed`,
/// sound to `sound`, and what encodes its size and its end to `report`.
fn route_events(
    picture: Picture,
    feed: VideoFeed,
    sound: ShareSound,
    report: UnboundedSender<CaptureReport>,
) -> impl for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync + 'static {
    move |event| match event {
        CaptureEvent::Frame(frame) => {
            if let Some(surface) = frame.surface() {
                feed.show(surface);
            }
            picture.send(frame);
        }
        CaptureEvent::Sound(samples) => sound.send(samples),
        CaptureEvent::Sized { width, height } => {
            let encoder = PictureEncoder::taking(width, height);
            // Frames the published encoder doesn't take wait for the next.
            picture.encode_with(encoder);
            // The share may be gone by now.
            drop(report.send(CaptureReport::Resized(encoder)));
        }
        CaptureEvent::Ended(end) => drop(report.send(CaptureReport::Ended(end))),
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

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
    async fn a_size_the_capture_reports_says_which_encoder_takes_it() {
        let (report, mut reports) = unbounded_channel();
        let events = route_events(Picture::new(), VideoFeed::new(), make_sound().1, report);

        events(CaptureEvent::Sized {
            width: 5120,
            height: 2880,
        });

        assert!(matches!(
            reports.recv().await,
            Some(CaptureReport::Resized(PictureEncoder::Software))
        ));
    }
}
