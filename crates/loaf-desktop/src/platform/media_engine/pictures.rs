//! The pictures a connection carries, and their frames.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use std::sync::Mutex;

use futures_util::StreamExt as _;
use gpui::{I420Planes, SurfaceSource, VideoFrameError, VideoStream, YuvMatrix, YuvRange};
use livekit::Room;
use livekit::publication::RemoteTrackPublication;
use livekit::track::{RemoteTrack, TrackKind, TrackSource};
#[cfg(target_os = "macos")]
use livekit::webrtc::video_frame::native::NativeBuffer;
use livekit::webrtc::video_frame::{BoxVideoBuffer, BoxVideoFrame, I420Buffer, VideoRotation};
use livekit::webrtc::video_stream::native::{NativeVideoStream, NativeVideoStreamOptions};
use livekit::webrtc::video_track::RtcVideoTrack;
use loaf_core::calls::{PictureId, PictureKind};
use loaf_core::ports::media_engine::MediaPicture;
use tokio::task::JoinHandle;

use super::lock;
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
    /// What the picture is received through; `None` for this device's own
    /// camera.
    subscription: Option<Arc<dyn PictureSubscription>>,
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
    /// sending the rest until they are drawn again.
    pub fn set_drawn(&self, drawn: &[PictureId]) {
        let pictures = lock(&self.pictures);
        for (id, shown) in &pictures.shown {
            if let Some(subscription) = &shown.subscription {
                subscription.set_received(drawn.contains(id));
            }
        }
    }

    /// A new picture someone else sends, received through `subscription`:
    /// its id and the feed its frames go into. It isn't received until it
    /// is drawn.
    #[must_use]
    pub fn add_received(&self, subscription: Arc<dyn PictureSubscription>) -> (PictureId, VideoFeed) {
        let mut pictures = lock(&self.pictures);
        let id = pictures.next_id();
        let feed = VideoFeed::new();
        subscription.set_received(false);
        pictures.shown.insert(
            id,
            Shown {
                feed: feed.clone(),
                subscription: Some(subscription),
            },
        );
        (id, feed)
    }

    /// A new picture of this device's own, whose frames are in `feed`.
    #[must_use]
    pub fn add_own(&self, feed: VideoFeed) -> PictureId {
        let mut pictures = lock(&self.pictures);
        let id = pictures.next_id();
        pictures.shown.insert(
            id,
            Shown {
                feed,
                subscription: None,
            },
        );
        id
    }

    /// Forgets the picture `id`, which has ended.
    pub(super) fn remove(&self, id: PictureId) {
        lock(&self.pictures).shown.remove(&id);
    }
}

/// What a track of `kind` from `source` shows; `None` for one that is no
/// picture. A video track that doesn't say is taken for a camera.
pub(super) fn picture_kind(kind: TrackKind, source: TrackSource) -> Option<PictureKind> {
    match (kind, source) {
        (TrackKind::Video, TrackSource::Screenshare) => Some(PictureKind::Screen),
        (TrackKind::Video, _) => Some(PictureKind::Camera),
        (TrackKind::Audio, _) => None,
    }
}

/// The pictures one connection carries.
pub(super) struct ConnectionPictures {
    /// Where the pictures' frames are handed out.
    frames: PictureFrames,
    /// The pictures others send that are subscribed and not muted, by
    /// their track.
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
    /// Reads the track's frames into the picture's feed.
    _reader: Reader,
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
        self.own_share = Some(self.own_picture(identity, PictureKind::Screen, feed));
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
    /// subscribed one and drops each that ended or was muted. All the
    /// pictures, when they differ from the ones reported last. Needs a
    /// Tokio runtime.
    pub(super) fn follow(&mut self, room: &Room) -> Option<Vec<MediaPicture>> {
        let mut sent = BTreeMap::new();
        for participant in room.remote_participants().into_values() {
            for publication in participant.track_publications().into_values() {
                let Some(kind) = picture_kind(publication.kind(), publication.source()) else {
                    continue;
                };
                if publication.is_muted() {
                    continue;
                }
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
            if self.remote.contains_key(&track_id) {
                continue;
            }
            let (id, feed) = self.frames.add_received(Arc::new(publication));
            self.remote.insert(
                track_id,
                RemotePicture {
                    picture: MediaPicture { identity, kind, id },
                    _reader: Reader::start(track.rtc_track(), feed),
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

/// Reads a track's frames into a feed until it is dropped.
struct Reader(JoinHandle<()>);

impl Reader {
    /// Reads the frames of `track` into `feed`. A frame that arrives
    /// before the last was taken replaces it. Needs a Tokio runtime.
    fn start(track: RtcVideoTrack, feed: VideoFeed) -> Self {
        Self(tokio::spawn(async move {
            let options = NativeVideoStreamOptions {
                queue_size_frames: Some(1),
            };
            let mut frames = NativeVideoStream::with_options(track, options);
            let stream = VideoStream::new();
            let mut last_drawable = true;
            while let Some(frame) = frames.next().await {
                match surface_of(frame, &stream) {
                    Ok(surface) => {
                        last_drawable = true;
                        feed.show(surface);
                    }
                    // Said once for a run of them.
                    Err(error) => {
                        if last_drawable {
                            tracing::warn!(%error, "a picture's frames can't be drawn");
                        }
                        last_drawable = false;
                    }
                }
            }
        }))
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// `frame`, a frame of `stream`, as GPUI draws it, its pixels shared: the
/// pixel buffer when the frame has one in the format GPUI draws, its I420
/// planes otherwise. A frame in another format is
/// converted to I420 first.
///
/// # Errors
///
/// Why GPUI can't draw the frame.
fn surface_of(frame: BoxVideoFrame, stream: &VideoStream) -> Result<SurfaceSource, VideoFrameError> {
    let rotation = turn(frame.rotation);
    #[cfg(target_os = "macos")]
    if let Some(surface) = frame
        .buffer
        .as_native()
        .and_then(NativeBuffer::retained_pixel_buffer)
        .and_then(|buffer| SurfaceSource::drawable(buffer, rotation))
    {
        return Ok(surface);
    }
    let planes = Planes::from(frame.buffer);
    let frame = stream.frame(Arc::new(planes), YuvMatrix::default(), YuvRange::default(), rotation)?;
    Ok(frame.into())
}

/// The turn that shows a frame upright, as GPUI names it.
const fn turn(rotation: VideoRotation) -> gpui::VideoRotation {
    match rotation {
        VideoRotation::VideoRotation0 => gpui::VideoRotation::None,
        VideoRotation::VideoRotation90 => gpui::VideoRotation::Quarter,
        VideoRotation::VideoRotation180 => gpui::VideoRotation::Half,
        VideoRotation::VideoRotation270 => gpui::VideoRotation::ThreeQuarters,
    }
}

/// A decoded frame's I420 planes, read where `WebRTC` keeps them.
struct Planes(BoxVideoBuffer);

impl From<BoxVideoBuffer> for Planes {
    /// The planes of `buffer`: its own when it is I420, converted
    /// otherwise.
    fn from(buffer: BoxVideoBuffer) -> Self {
        if buffer.as_i420().is_some() {
            Self(buffer)
        } else {
            Self(Box::new(buffer.to_i420()))
        }
    }
}

impl I420Planes for Planes {
    fn width(&self) -> u32 {
        self.0.width()
    }

    fn height(&self) -> u32 {
        self.0.height()
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        // Always I420: `from` made it so. The buffer stays boxed because
        // taking an `I420Buffer` out of it copies the frame.
        let Some(buffer) = self.0.as_i420() else {
            return (&[], 0);
        };
        plane_of(buffer, index)
    }
}

/// The plane `index` of `buffer` and how far apart its rows are: luma,
/// then blue, then red.
pub(in crate::platform) fn plane_of(buffer: &I420Buffer, index: usize) -> (&[u8], u32) {
    let (luma, blue, red) = buffer.data();
    let (luma_stride, blue_stride, red_stride) = buffer.strides();
    match index {
        0 => (luma, luma_stride),
        1 => (blue, blue_stride),
        _ => (red, red_stride),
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
    use crate::ui::video::VideoFeed;

    #[test]
    fn a_video_track_is_a_camera_unless_it_shares_a_screen() {
        assert_eq!(
            picture_kind(TrackKind::Video, TrackSource::Camera),
            Some(PictureKind::Camera)
        );
        assert_eq!(
            picture_kind(TrackKind::Video, TrackSource::Unknown),
            Some(PictureKind::Camera)
        );
        assert_eq!(
            picture_kind(TrackKind::Video, TrackSource::Screenshare),
            Some(PictureKind::Screen)
        );
    }

    #[test]
    fn an_audio_track_is_no_picture() {
        assert_eq!(picture_kind(TrackKind::Audio, TrackSource::Microphone), None);
        assert_eq!(picture_kind(TrackKind::Audio, TrackSource::ScreenshareAudio), None);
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
        let (camera_id, _) = frames.add_received(camera.subscription());
        let (_, _) = frames.add_received(screen.subscription());

        frames.set_drawn(&[camera_id]);
        assert_eq!((camera.received(), screen.received()), (Some(true), Some(false)));

        frames.set_drawn(&[]);
        assert_eq!(camera.received(), Some(false));
    }

    #[test]
    fn a_picture_that_starts_while_none_is_drawn_isnt_received() {
        let frames = PictureFrames::default();
        let camera = FakeSubscription::default();
        frames.set_drawn(&[]);

        let (_, _) = frames.add_received(camera.subscription());

        assert_eq!(camera.received(), Some(false));
    }
}
