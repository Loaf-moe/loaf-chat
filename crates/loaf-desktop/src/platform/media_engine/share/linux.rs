//! The share's picture on Linux: each captured picture is encoded here as
//! H.264, in hardware where the machine has it, and `LiveKit` sends the
//! encoded frames as they are.

use alloc::sync::{Arc, Weak};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use futures_util::FutureExt as _;
use livekit::options::{TrackPublishOptions, VideoCodec};
use livekit::participant::LocalParticipant;
use livekit::track::{LocalTrack, LocalVideoTrack, TrackSource};
use livekit::webrtc::rtp_sender::VideoEncoderBackend;
use livekit::webrtc::video_source::RtcVideoSource;
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_codecs::{Bitrate, CapturedPicture, Colour, EncoderConfig, FrameRate, Size};
use loaf_core::calls::{ShareError, ShareFrameRate, ShareQuality};
use loaf_core::ports::media_engine::ShareUnsent;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use super::{
    FIRST_SIZE, SHARE_ENCODING, SHARE_SOURCES, SHARE_TRACK, ShareOver, ShareSound, ShareStart, ShareSwitch,
    StartedShare, make_sound, share_unsent, sound_options, unpublish,
};
use crate::platform::media_engine::picture_encoder::{NotEncoded, PictureEncoder};
use crate::platform::screen_capture::{CaptureEnd, CaptureEvent, ScreenCapture};
use crate::ui::video::VideoFeed;

/// The name of the thread the share's pictures are encoded on.
const ENCODER_THREAD: &str = "share-encoder";

/// The bitrates a share starts at, at 15, 30 and 60 frames a second (0.6,
/// 1 and 1.5 times as much), for pictures of up to 720, 1080 and 1440
/// rows and for taller ones.
const STARTING_BITRATES: [[Bitrate; 3]; 4] = [
    [
        Bitrate::new(900_000).unwrap(),
        Bitrate::new(1_500_000).unwrap(),
        Bitrate::new(2_250_000).unwrap(),
    ],
    [
        Bitrate::new(1_800_000).unwrap(),
        Bitrate::new(3_000_000).unwrap(),
        Bitrate::new(4_500_000).unwrap(),
    ],
    [
        Bitrate::new(3_000_000).unwrap(),
        Bitrate::new(5_000_000).unwrap(),
        Bitrate::new(7_500_000).unwrap(),
    ],
    [
        Bitrate::new(4_800_000).unwrap(),
        Bitrate::new(8_000_000).unwrap(),
        Bitrate::new(12_000_000).unwrap(),
    ],
];

/// The frame rates a share is encoded for: 15, 30 and 60 frames a second.
const FRAME_RATES: [FrameRate; 3] = [
    FrameRate::new(15).unwrap(),
    FrameRate::new(30).unwrap(),
    FrameRate::new(60).unwrap(),
];

/// How the share's track is encoded at `quality` for pictures of a size:
/// at the quality's frame rate, starting at a bitrate that goes with the
/// picture's rows and that rate until `LiveKit` asks for another.
fn share_config(quality: ShareQuality) -> impl Fn(Size, Colour) -> EncoderConfig + Send + 'static {
    move |size, colour| {
        let [up_to_720, up_to_1080, up_to_1440, taller] = STARTING_BITRATES;
        let [at_15, at_30, at_60] = match size.height() {
            ..=720 => up_to_720,
            721..=1080 => up_to_1080,
            1081..=1440 => up_to_1440,
            _ => taller,
        };
        let [fps_15, fps_30, fps_60] = FRAME_RATES;
        let (frame_rate, bitrate) = match quality.frame_rate {
            ShareFrameRate::Fps15 => (fps_15, at_15),
            ShareFrameRate::Fps30 => (fps_30, at_30),
            ShareFrameRate::Fps60 => (fps_60, at_60),
        };
        EncoderConfig::new(size, colour, frame_rate, bitrate)
    }
}

/// What a capture and its encoder tell the connection.
enum Report {
    /// The content is captured.
    Captured,
    /// The capture is over.
    Ended(CaptureEnd),
    /// The pictures are no longer encoded.
    NotEncoded(NotEncoded),
}

/// The share's picture on its way out.
#[derive(Clone)]
pub(super) struct Picture(Arc<Outgoing>);

/// Where the share's pictures are encoded and where its frames go.
struct Outgoing {
    /// Where the encoded frames go to be sent.
    frames: NativeVideoSource,
    /// What encodes the pictures; `None` when its thread didn't start,
    /// which was reported.
    encoder: Option<PictureEncoder>,
    /// The frame rate the pictures are encoded for.
    frames_a_second: AtomicU8,
}

impl Picture {
    /// A picture with no frame yet, encoded at `quality`. `report` gets
    /// why it is no longer encoded, when it isn't.
    fn new(quality: ShareQuality, report: &UnboundedSender<Report>) -> Self {
        let frames = NativeVideoSource::new_encoded_screen(FIRST_SIZE);
        let stopped = report.clone();
        let started = PictureEncoder::start(
            ENCODER_THREAD,
            share_config(quality),
            frames.clone(),
            // The share may be gone by now.
            move |error| drop(stopped.send(Report::NotEncoded(error))),
        );
        let encoder = started
            .map_err(|error| drop(report.send(Report::NotEncoded(error))))
            .ok();
        let outgoing = Arc::new(Outgoing {
            frames,
            encoder,
            frames_a_second: AtomicU8::new(quality.frame_rate.frames_a_second()),
        });
        // A screen that isn't changing gives no picture to answer a
        // keyframe request with, so the newest is encoded again.
        let asked = Arc::downgrade(&outgoing);
        outgoing.frames.on_keyframe_request(move || {
            if let Some(outgoing) = Weak::upgrade(&asked)
                && let Some(encoder) = &outgoing.encoder
            {
                encoder.encode_newest_as_keyframe();
            }
        });
        Self(outgoing)
    }

    /// Hands `picture` to the encoder.
    fn send(&self, picture: CapturedPicture) {
        if let Some(encoder) = &self.0.encoder {
            encoder.send(picture);
        }
    }

    /// Encodes at `quality` from here on. Another frame rate takes an
    /// encoder opened for it, which starts with the newest picture.
    pub(super) fn encode_at(&self, quality: ShareQuality) {
        let frames_a_second = quality.frame_rate.frames_a_second();
        if self.0.frames_a_second.swap(frames_a_second, Ordering::Relaxed) != frames_a_second
            && let Some(encoder) = &self.0.encoder
        {
            encoder.encode_as(share_config(quality));
        }
    }

    /// Whether the backend is meant to have the picture: always, once the
    /// share has started.
    #[expect(
        clippy::unused_self,
        reason = "the macOS picture's answer changes while it is published again"
    )]
    pub(super) const fn is_published(&self) -> bool {
        true
    }

    /// The picture's track, and how it is published: as the one H.264
    /// stream the encoder makes, up to the largest choice.
    fn track(&self) -> (LocalVideoTrack, TrackPublishOptions) {
        let track = LocalVideoTrack::create_video_track(SHARE_TRACK, RtcVideoSource::Native(self.0.frames.clone()));
        let options = TrackPublishOptions {
            source: TrackSource::Screenshare,
            video_codec: VideoCodec::H264,
            video_encoding: Some(SHARE_ENCODING),
            video_encoder: VideoEncoderBackend::PreEncoded,
            simulcast: false,
            ..TrackPublishOptions::default()
        };
        (track, options)
    }
}

/// Resolves with why the share is over: its capture ended, its pictures
/// are no longer encoded, or `stopped` was sent or dropped.
async fn send_until_over(mut reports: UnboundedReceiver<Report>, mut stopped: oneshot::Receiver<()>) -> ShareOver {
    loop {
        let report = select! {
            report = reports.recv() => report,
            _ = &mut stopped => return ShareOver::ByPerson,
        };
        match report {
            // A new pick or another size: the encoder follows each picture's.
            Some(Report::Captured) => {}
            Some(Report::Ended(end)) => return end.into(),
            Some(Report::NotEncoded(error)) => return ShareOver::Unsent(ShareError::from(error).into()),
            None => return ShareOver::Unsent(ShareError::CaptureLost.into()),
        }
    }
}

/// Asks the person what to share, captures it at `quality` and sends its
/// picture, and its sound where that is captured, through `participant`;
/// each frame goes to the encoder and to the started share's feed. This
/// waits for the person to pick.
///
/// # Errors
///
/// Why the screen isn't captured or encoded, or why the backend has no
/// track of it.
pub(in crate::platform::media_engine) async fn start_share(
    participant: LocalParticipant,
    quality: ShareQuality,
    switch: Arc<ShareSwitch>,
) -> Result<ShareStart, ShareUnsent> {
    let (report, mut reports) = unbounded_channel();
    let picture = Picture::new(quality, &report);
    let (sound_track, sound) = make_sound();
    let feed = VideoFeed::new();
    let is_silent = Arc::new(AtomicBool::new(false));
    let events = route_events(picture.clone(), feed.clone(), sound, Arc::clone(&is_silent), report);
    let capture = ScreenCapture::pick(quality, events);
    let first = select! {
        first = reports.recv() => first,
        () = switch.turned_off() => return Ok(ShareStart::StoppedMeanwhile),
    };
    match first {
        Some(Report::Captured) => {}
        Some(Report::Ended(CaptureEnd::ByPerson)) => return Ok(ShareStart::EndedByPerson),
        Some(Report::Ended(CaptureEnd::Failed(error))) => return Err(error.into()),
        Some(Report::NotEncoded(error)) => return Err(ShareError::from(error).into()),
        None => return Err(ShareError::CaptureLost.into()),
    }
    let (track, options) = picture.track();
    participant
        .publish_track(LocalTrack::Video(track), options)
        .await
        .map_err(|error| share_unsent(&error))?;
    // A capture says it has no sound before it says it is captured.
    if !is_silent.load(Ordering::Relaxed)
        && let Err(error) = participant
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
    let sending = send_until_over(reports, stopped);
    Ok(ShareStart::Started(StartedShare {
        capture,
        feed,
        picture,
        sending: Some(sending.boxed()),
        stop,
        participant,
    }))
}

/// Routes a capture's events: frames go into `feed` and to `picture`,
/// sound to `sound`, a capture with no sound sets `is_silent`, and that
/// the content is captured and the capture's end go to `report`.
fn route_events(
    picture: Picture,
    feed: VideoFeed,
    sound: ShareSound,
    is_silent: Arc<AtomicBool>,
    report: UnboundedSender<Report>,
) -> impl for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync + 'static {
    move |event| match event {
        CaptureEvent::Frame(frame) => {
            if let Some(surface) = frame.surface_on(&feed) {
                feed.show(surface);
            }
            picture.send(frame.into_picture());
        }
        CaptureEvent::Sound(samples) => sound.send(samples),
        CaptureEvent::NoSound => is_silent.store(true, Ordering::Relaxed),
        // The share may be gone by now.
        CaptureEvent::Sized { width: _, height: _ } => drop(report.send(Report::Captured)),
        CaptureEvent::Ended(end) => drop(report.send(Report::Ended(end))),
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_codecs::{EncoderError, Matrix, Range};
    use loaf_core::calls::ShareResolution;

    use super::*;

    /// The bitrate a share of `width` by `height` starts at with
    /// `frame_rate`.
    fn starting_bits(width: u32, height: u32, frame_rate: ShareFrameRate) -> u32 {
        let quality = ShareQuality {
            resolution: ShareResolution::Source,
            frame_rate,
        };
        let bt709 = Colour::new(Matrix::Bt709, Range::Limited);
        let config = share_config(quality)(Size::new(width, height).unwrap(), bt709);
        config.bitrate().bits_a_second()
    }

    #[test]
    fn a_higher_frame_rate_starts_at_a_higher_bitrate() {
        let at = |frame_rate| starting_bits(1920, 1080, frame_rate);

        assert!(at(ShareFrameRate::Fps60) > at(ShareFrameRate::Fps30));
        assert!(at(ShareFrameRate::Fps30) > at(ShareFrameRate::Fps15));
    }

    #[test]
    fn a_taller_picture_starts_at_a_higher_bitrate() {
        let at = |width, height| starting_bits(width, height, ShareFrameRate::Fps30);

        assert!(at(1280, 720) < at(1920, 1080));
        assert!(at(1920, 1080) < at(2560, 1440));
        assert!(at(2560, 1440) < at(3840, 2160));
    }

    #[tokio::test]
    async fn a_capture_with_no_sound_is_noted_before_it_is_captured() {
        let (report, mut reports) = unbounded_channel();
        let quality = ShareQuality {
            resolution: ShareResolution::Source,
            frame_rate: ShareFrameRate::Fps30,
        };
        let is_silent = Arc::new(AtomicBool::new(false));
        let picture = Picture::new(quality, &report);
        let events = route_events(
            picture,
            VideoFeed::new(),
            make_sound().1,
            Arc::clone(&is_silent),
            report,
        );

        events(CaptureEvent::NoSound);
        events(CaptureEvent::Sized {
            width: 1920,
            height: 1080,
        });

        assert!(matches!(reports.recv().await, Some(Report::Captured)));
        assert!(is_silent.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn a_share_ends_when_its_pictures_are_no_longer_encoded() {
        let (report, reports) = unbounded_channel();
        let (_stop, stopped) = oneshot::channel();

        let error = NotEncoded::Encoder(EncoderError::NoEncoder { tried: Vec::new() });
        report.send(Report::NotEncoded(error)).unwrap();

        let over = send_until_over(reports, stopped).await;
        assert!(matches!(
            over,
            ShareOver::Unsent(ShareUnsent::Share(ShareError::NotEncoded { text: _ }))
        ));
    }
}
