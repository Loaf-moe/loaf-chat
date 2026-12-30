//! The pictures a connection carries, and their frames.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use std::sync::Mutex;

use livekit::Room;
use livekit::publication::RemoteTrackPublication;
use livekit::track::{RemoteTrack, TrackKind, TrackSource};
use livekit::webrtc::video_frame::{EncodedFrameType, EncodedVideoCodec, VideoRotation};
use livekit::webrtc::video_stream::native::{
    NativeEncodedVideoStream, NativeEncodedVideoStreamOptions, ReceivedEncodedFrame,
};
use livekit::webrtc::video_track::RtcVideoTrack;
use loaf_codecs::{Codec, FrameKind, Timestamp};
use loaf_core::calls::{PictureId, PictureKind};
use loaf_core::ports::media_engine::MediaPicture;

use super::lock;
use super::picture_decoder::{PictureDecoder, ReceivedFrame, Wanted};
use crate::ui::video::VideoFeed;

/// The frames of the pictures the engine's connections carry: each
/// picture's newest frame is in its feed. Clones share the pictures.
#[derive(Clone, Default)]
pub struct PictureFrames {
    /// The pictures.
    pictures: Arc<Mutex<Pictures>>,
}

/// The pictures of every connection.
#[derive(Default)]
struct Pictures {
    /// Each picture's feed and, for one someone else sends, what it is
    /// received through.
    shown: BTreeMap<PictureId, Shown>,
    /// The number the next picture gets.
    next: u64,
}

impl Pictures {
    /// The id of the next picture.
    fn next_id(&mut self) -> PictureId {
        let id = PictureId::from(self.next);
        self.next = self.next.saturating_add(1);
        id
    }
}

/// A picture's frames.
struct Shown {
    /// The picture's newest frame.
    feed: VideoFeed,
    /// How the picture is received; `None` for one of this device's own.
    received: Option<Received>,
}

/// How a picture someone else sends is received.
struct Received {
    /// What it is received through.
    subscription: Arc<dyn PictureSubscription>,
    /// Whether its frames are wanted, as its decoder reads it.
    wanted: Wanted,
}

/// What a picture someone else sends is received through.
pub trait PictureSubscription: Send + Sync {
    /// Has the backend send the picture, or stop sending it.
    fn set_received(&self, received: bool);
}

impl PictureSubscription for RemoteTrackPublication {
    fn set_received(&self, received: bool) {
        if self.is_enabled() != received {
            self.set_enabled(received);
        }
    }
}

impl PictureFrames {
    /// The feed of the picture `id`; `None` once the picture has ended.
    #[must_use]
    pub fn feed(&self, id: PictureId) -> Option<VideoFeed> {
        lock(&self.pictures).shown.get(&id).map(|shown| shown.feed.clone())
    }

    /// Receives the pictures `drawn` and no other: the backend stops
    /// sending the rest until they are drawn again. A picture that is no
    /// longer drawn shows nothing, and the frames still on their way to
    /// it are let go, so it starts from a new frame when it is drawn
    /// again.
    pub fn set_drawn(&self, drawn: &[PictureId]) {
        let pictures = lock(&self.pictures);
        for (id, shown) in &pictures.shown {
            let Some(received) = &shown.received else {
                continue;
            };
            let is_drawn = drawn.contains(id);
            received.subscription.set_received(is_drawn);
            if received.wanted.get() && !is_drawn {
                received.wanted.set(false);
                shown.feed.clear();
            } else {
                received.wanted.set(is_drawn);
            }
        }
    }

    /// A new picture someone else sends, received through `subscription`:
    /// its id, the feed its frames go into, and whether its frames are
    /// wanted, for what decodes them. It isn't received until it is drawn.
    #[must_use]
    pub fn add_received(&self, subscription: Arc<dyn PictureSubscription>) -> (PictureId, VideoFeed, Wanted) {
        let mut pictures = lock(&self.pictures);
        let id = pictures.next_id();
        let (feed, wanted) = (VideoFeed::new(), Wanted::new(false));
        subscription.set_received(false);
        pictures.shown.insert(
            id,
            Shown {
                feed: feed.clone(),
                received: Some(Received {
                    subscription,
                    wanted: wanted.clone(),
                }),
            },
        );
        (id, feed, wanted)
    }

    /// A new picture of this device's own, whose frames are in `feed`.
    #[must_use]
    pub fn add_own(&self, feed: VideoFeed) -> PictureId {
        let mut pictures = lock(&self.pictures);
        let id = pictures.next_id();
        pictures.shown.insert(id, Shown { feed, received: None });
        id
    }

    /// Forgets the picture `id`, which has ended.
    pub(super) fn remove(&self, id: PictureId) {
        lock(&self.pictures).shown.remove(&id);
    }
}

/// What a track of `kind` from `source`, `muted` or not, shows; `None`
/// for one that is no picture. A video track that doesn't say is taken for
/// a camera. A muted camera is turned off; a muted screen share is paused.
pub(super) fn picture_kind(kind: TrackKind, source: TrackSource, muted: bool) -> Option<PictureKind> {
    match (kind, source, muted) {
        (TrackKind::Video, TrackSource::Screenshare, paused) => Some(PictureKind::Screen { paused }),
        (TrackKind::Video, _, false) => Some(PictureKind::Camera),
        (TrackKind::Video, _, true) | (TrackKind::Audio, _, _) => None,
    }
}

/// The pictures one connection carries.
pub(super) struct ConnectionPictures {
    /// Where the pictures' frames are handed out.
    frames: PictureFrames,
    /// The pictures others send that are subscribed, by their track:
    /// cameras that aren't muted, and screen shares.
    remote: BTreeMap<String, RemotePicture>,
    /// This device's camera, while it is captured.
    own_camera: Option<OwnPicture>,
    /// This device's screen share, while it is captured.
    own_share: Option<OwnPicture>,
    /// The pictures as last reported.
    reported: Vec<MediaPicture>,
}

/// A picture this device captures and sends.
struct OwnPicture {
    /// The picture it sends.
    picture: MediaPicture,
    /// The feed its frames go into.
    feed: VideoFeed,
}

impl OwnPicture {
    /// Ends the picture, which is no longer captured: its feed shows
    /// nothing and `frames` lets its frames go.
    fn end(self, frames: &PictureFrames) {
        self.feed.clear();
        frames.remove(self.picture.id);
    }
}

/// A picture someone else sends.
struct RemotePicture {
    /// Who sends what.
    picture: MediaPicture,
    /// Decodes the track's frames into the picture's feed.
    _decoder: Option<PictureDecoder>,
}

impl ConnectionPictures {
    /// The pictures this device captures and sends now.
    fn own_pictures(&self) -> impl Iterator<Item = &OwnPicture> {
        self.own_camera.iter().chain(&self.own_share)
    }

    /// No pictures yet; their frames will be handed out by `frames`.
    pub(super) fn new(frames: PictureFrames) -> Self {
        Self {
            frames,
            remote: BTreeMap::new(),
            own_camera: None,
            own_share: None,
            reported: Vec::new(),
        }
    }

    /// Makes this device's camera, sent as `identity` and captured into
    /// `feed`, one of the connection's pictures: a new picture each time
    /// it starts.
    pub(super) fn show_own_camera(&mut self, identity: &str, feed: VideoFeed) {
        self.hide_own_camera();
        self.own_camera = Some(self.own_picture(identity, PictureKind::Camera, feed));
    }

    /// Makes this device's screen share, sent as `identity` and captured
    /// into `feed`, one of the connection's pictures: a new picture each
    /// time one starts.
    pub(super) fn show_own_share(&mut self, identity: &str, feed: VideoFeed) {
        self.hide_own_share();
        self.own_share = Some(self.own_picture(identity, PictureKind::Screen { paused: false }, feed));
    }

    /// Marks this device's screen share paused or not.
    pub(super) fn pause_own_share(&mut self, paused: bool) {
        if let Some(own) = &mut self.own_share {
            own.picture.kind = PictureKind::Screen { paused };
        }
    }

    /// Ends the picture of this device's screen share, which is no longer
    /// captured.
    pub(super) fn hide_own_share(&mut self) {
        if let Some(own) = self.own_share.take() {
            own.end(&self.frames);
        }
    }

    /// A new picture of `kind` that this device sends as `identity` and
    /// captures into `feed`.
    fn own_picture(&self, identity: &str, kind: PictureKind, feed: VideoFeed) -> OwnPicture {
        OwnPicture {
            picture: MediaPicture {
                identity: identity.to_owned(),
                kind,
                id: self.frames.add_own(feed.clone()),
            },
            feed,
        }
    }

    /// Ends the picture of this device's camera, which is no longer
    /// captured.
    pub(super) fn hide_own_camera(&mut self) {
        if let Some(own) = self.own_camera.take() {
            own.end(&self.frames);
        }
    }

    /// Takes in the video tracks `room` has now: starts reading each newly
    /// subscribed one, drops each that ended or is a muted camera, and
    /// marks each screen share paused while it is muted. All the
    /// pictures, when they differ from the ones reported last. Needs a
    /// Tokio runtime.
    pub(super) fn follow(&mut self, room: &Room) -> Option<Vec<MediaPicture>> {
        let mut sent = BTreeMap::new();
        for participant in room.remote_participants().into_values() {
            for publication in participant.track_publications().into_values() {
                let Some(kind) = picture_kind(publication.kind(), publication.source(), publication.is_muted()) else {
                    continue;
                };
                if let Some(RemoteTrack::Video(track)) = publication.track() {
                    sent.insert(
                        publication.sid().to_string(),
                        (participant.identity().0, kind, track, publication),
                    );
                }
            }
        }
        let frames = &self.frames;
        self.remote.retain(|track, remote| {
            let stays = sent.contains_key(track);
            if !stays {
                frames.remove(remote.picture.id);
            }
            stays
        });
        for (track_id, (identity, kind, track, publication)) in sent {
            if let Some(remote) = self.remote.get_mut(&track_id) {
                // A share paused or resumed keeps its decoder and last frame.
                remote.picture.kind = kind;
                continue;
            }
            let (id, feed, wanted) = self.frames.add_received(Arc::new(publication));
            self.remote.insert(
                track_id,
                RemotePicture {
                    picture: MediaPicture { identity, kind, id },
                    _decoder: decoder_of(track.rtc_track(), feed, wanted),
                },
            );
        }
        self.take_change()
    }

    /// All the pictures, when they differ from the ones reported last.
    pub(super) fn take_change(&mut self) -> Option<Vec<MediaPicture>> {
        let mut pictures: Vec<MediaPicture> = self
            .remote
            .values()
            .map(|remote| remote.picture.clone())
            .chain(self.own_pictures().map(|own| own.picture.clone()))
            .collect();
        pictures.sort_by_key(|picture| picture.id.get());
        (pictures != self.reported).then(|| {
            self.reported.clone_from(&pictures);
            pictures
        })
    }
}

impl Drop for ConnectionPictures {
    /// The connection's pictures end with it.
    fn drop(&mut self) {
        let own = self.own_pictures().map(|own| own.picture.id);
        for picture in self.remote.values().map(|remote| remote.picture.id).chain(own) {
            self.frames.remove(picture);
        }
    }
}

/// How many frames may wait for a picture's decoder. Past that the stream
/// lets them all go and asks the sender for a keyframe: about a second.
const WAITING_FRAMES: usize = 30;

/// Starts decoding the frames of `track` into `feed` while they are
/// `wanted`; `None` when the system doesn't start the decoder's thread,
/// which leaves the picture without frames. Needs a Tokio runtime.
fn decoder_of(track: RtcVideoTrack, feed: VideoFeed, wanted: Wanted) -> Option<PictureDecoder> {
    let mut options = NativeEncodedVideoStreamOptions::default();
    options.max_pending_frames = Some(WAITING_FRAMES);
    PictureDecoder::start(NativeEncodedVideoStream::new(track, options), feed, wanted)
        .inspect_err(|error| tracing::error!(%error, "a picture's decoder thread couldn't be started"))
        .ok()
}

impl ReceivedFrame for ReceivedEncodedFrame {
    fn codec(&self) -> Option<Codec> {
        match self.codec {
            EncodedVideoCodec::H264 => Some(Codec::H264),
            EncodedVideoCodec::VP8 => Some(Codec::Vp8),
            EncodedVideoCodec::VP9 => Some(Codec::Vp9),
            EncodedVideoCodec::AV1 => Some(Codec::Av1),
            // H.265, and any codec the fork comes to name.
            EncodedVideoCodec::H265 | _ => None,
        }
    }

    fn kind(&self) -> FrameKind {
        match self.frame_type {
            EncodedFrameType::Key => FrameKind::Key,
            EncodedFrameType::Delta => FrameKind::Delta,
        }
    }

    fn rotation(&self) -> gpui::VideoRotation {
        match self.rotation {
            VideoRotation::VideoRotation0 => gpui::VideoRotation::None,
            VideoRotation::VideoRotation90 => gpui::VideoRotation::Quarter,
            VideoRotation::VideoRotation180 => gpui::VideoRotation::Half,
            VideoRotation::VideoRotation270 => gpui::VideoRotation::ThreeQuarters,
        }
    }

    fn at(&self) -> Timestamp {
        Timestamp::from_micros(self.timestamp_us)
    }

    fn follows_a_gap(&self) -> bool {
        self.after_gap
    }

    fn data(&self) -> &[u8] {
        self.payload()
    }

    fn request_keyframe(&self) {
        Self::request_keyframe(self);
    }
}

#[cfg(test)]
mod unit_tests {
    use livekit::track::{TrackKind, TrackSource};
    use loaf_core::calls::PictureKind;

    use alloc::sync::Arc;
    use std::sync::Mutex;

    use super::super::lock;
    use super::{ConnectionPictures, PictureFrames, PictureSubscription, picture_kind};
    use crate::test_support::grey_frame;
    use crate::ui::video::VideoFeed;

    #[test]
    fn a_video_track_is_a_camera_unless_it_shares_a_screen() {
        assert_eq!(
            picture_kind(TrackKind::Video, TrackSource::Camera, false),
            Some(PictureKind::Camera)
        );
        assert_eq!(
            picture_kind(TrackKind::Video, TrackSource::Unknown, false),
            Some(PictureKind::Camera)
        );
        assert_eq!(
            picture_kind(TrackKind::Video, TrackSource::Screenshare, false),
            Some(PictureKind::Screen { paused: false })
        );
    }

    #[test]
    fn an_audio_track_is_no_picture() {
        assert_eq!(picture_kind(TrackKind::Audio, TrackSource::Microphone, false), None);
        assert_eq!(
            picture_kind(TrackKind::Audio, TrackSource::ScreenshareAudio, false),
            None
        );
    }

    #[test]
    fn a_muted_camera_is_no_picture() {
        assert_eq!(picture_kind(TrackKind::Video, TrackSource::Camera, true), None);
        assert_eq!(picture_kind(TrackKind::Video, TrackSource::Unknown, true), None);
    }

    #[test]
    fn a_muted_screen_share_is_a_paused_picture() {
        assert_eq!(
            picture_kind(TrackKind::Video, TrackSource::Screenshare, true),
            Some(PictureKind::Screen { paused: true })
        );
    }

    /// A picture's subscription that keeps whether it was last told to
    /// be received.
    #[derive(Clone, Default)]
    struct FakeSubscription(Arc<Mutex<Option<bool>>>);

    impl PictureSubscription for FakeSubscription {
        fn set_received(&self, received: bool) {
            *lock(&self.0) = Some(received);
        }
    }

    impl FakeSubscription {
        /// The subscription, as the frames hold it.
        fn subscription(&self) -> Arc<dyn PictureSubscription> {
            Arc::new(self.clone())
        }

        /// Whether it was last told to be received; `None` when it never
        /// was told.
        fn received(&self) -> Option<bool> {
            *lock(&self.0)
        }
    }

    #[test]
    fn this_devices_camera_is_a_new_picture_each_time_it_is_turned_on() {
        let frames = PictureFrames::default();
        let mut pictures = ConnectionPictures::new(frames.clone());
        pictures.show_own_camera("me", VideoFeed::new());
        let first = pictures.take_change().unwrap()[0].id;

        pictures.hide_own_camera();
        assert_eq!(pictures.take_change(), Some(Vec::new()));
        assert!(frames.feed(first).is_none());

        pictures.show_own_camera("me", VideoFeed::new());
        assert_ne!(pictures.take_change().unwrap()[0].id, first);
    }

    #[test]
    fn each_picture_has_its_own_feed_until_it_ends() {
        let frames = PictureFrames::default();
        let camera = frames.add_own(VideoFeed::new());
        let screen = frames.add_own(VideoFeed::new());

        assert_ne!(camera, screen);
        assert!(frames.feed(camera).is_some());

        frames.remove(camera);

        assert!(frames.feed(camera).is_none());
        assert!(frames.feed(screen).is_some());
    }

    #[test]
    fn a_picture_is_received_only_while_it_is_drawn() {
        let frames = PictureFrames::default();
        let (camera, screen) = (FakeSubscription::default(), FakeSubscription::default());
        let (camera_id, _, _) = frames.add_received(camera.subscription());
        let (_, _, _) = frames.add_received(screen.subscription());

        frames.set_drawn(&[camera_id]);
        assert_eq!((camera.received(), screen.received()), (Some(true), Some(false)));

        frames.set_drawn(&[]);
        assert_eq!(camera.received(), Some(false));
    }

    #[test]
    fn a_picture_that_stops_being_drawn_shows_nothing_and_isnt_decoded() {
        let frames = PictureFrames::default();
        let (id, feed, wanted) = frames.add_received(FakeSubscription::default().subscription());
        assert!(!wanted.get(), "nothing is decoded before the picture is drawn");
        frames.set_drawn(&[id]);
        assert!(wanted.get());
        feed.show(grey_frame());

        frames.set_drawn(&[]);

        assert!(!feed.has_frame());
        assert!(!wanted.get());
    }

    #[test]
    fn a_picture_that_starts_while_none_is_drawn_isnt_received() {
        let frames = PictureFrames::default();
        let camera = FakeSubscription::default();
        frames.set_drawn(&[]);

        let (_, _, _) = frames.add_received(camera.subscription());

        assert_eq!(camera.received(), Some(false));
    }
}
