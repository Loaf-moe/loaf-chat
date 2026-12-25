//! The pictures a connection carries, and their frames.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use futures_util::StreamExt as _;
use gpui::{I420Planes, SurfaceSource, VideoStream, YuvMatrix, YuvRange};
use livekit::Room;
use livekit::publication::RemoteTrackPublication;
use livekit::track::{RemoteTrack, TrackKind, TrackSource};
#[cfg(target_os = "macos")]
use livekit::webrtc::video_frame::native::NativeBuffer;
use livekit::webrtc::video_frame::{BoxVideoBuffer, BoxVideoFrame, VideoRotation};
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
    /// Each picture's feed and, for one someone else sends, what it is
    /// subscribed through.
    shown: Arc<Mutex<BTreeMap<PictureId, Shown>>>,
    /// The number the next picture gets.
    next: Arc<AtomicU64>,
    /// The pictures that are drawn, as last told.
    drawn: Arc<Mutex<Vec<PictureId>>>,
}

/// A picture's frames.
struct Shown {
    /// The picture's newest frame.
    feed: VideoFeed,
    /// What the picture is subscribed through; `None` for this device's
    /// own camera.
    publication: Option<RemoteTrackPublication>,
}

impl PictureFrames {
    /// The feed of the picture `id`; `None` once the picture has ended.
    #[must_use]
    pub fn feed(&self, id: PictureId) -> Option<VideoFeed> {
        lock(&self.shown).get(&id).map(|shown| shown.feed.clone())
    }

    /// Receives the pictures `drawn` and no other: the backend stops
    /// sending the rest until they are drawn again.
    pub fn set_drawn(&self, drawn: &[PictureId]) {
        drawn.clone_into(&mut lock(&self.drawn));
        for (id, shown) in lock(&self.shown).iter() {
            let Some(publication) = &shown.publication else {
                continue;
            };
            let enabled = drawn.contains(id);
            if publication.is_enabled() != enabled {
                publication.set_enabled(enabled);
            }
        }
    }

    /// The pictures that are drawn, as last told.
    #[must_use]
    pub fn drawn(&self) -> Vec<PictureId> {
        lock(&self.drawn).clone()
    }

    /// A new picture, subscribed through `publication` when someone else
    /// sends it: its id and the feed its frames go into.
    #[must_use]
    pub fn add(&self, publication: Option<RemoteTrackPublication>) -> (PictureId, VideoFeed) {
        let id = PictureId::from(self.next.fetch_add(1, Ordering::Relaxed));
        let feed = VideoFeed::new();
        lock(&self.shown).insert(
            id,
            Shown {
                feed: feed.clone(),
                publication,
            },
        );
        (id, feed)
    }

    /// Forgets the picture `id`, which has ended.
    pub(super) fn remove(&self, id: PictureId) {
        lock(&self.shown).remove(&id);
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
    /// This device's camera, from when it starts until it is turned off.
    own: Option<OwnCamera>,
    /// The pictures as last reported.
    reported: Vec<MediaPicture>,
}

/// This device's camera.
struct OwnCamera {
    /// The picture it sends.
    picture: MediaPicture,
    /// The feed its frames go into.
    feed: VideoFeed,
    /// Whether it is captured and so one of the connection's pictures.
    captured: bool,
}

/// A picture someone else sends.
struct RemotePicture {
    /// Who sends what.
    picture: MediaPicture,
    /// Reads the track's frames into the picture's feed.
    _reader: Reader,
}

impl ConnectionPictures {
    /// No pictures yet; their frames will be handed out by `frames`.
    pub(super) fn new(frames: PictureFrames) -> Self {
        Self {
            frames,
            remote: BTreeMap::new(),
            own: None,
            reported: Vec::new(),
        }
    }

    /// The feed the frames of this device's camera, sent as `identity`, go
    /// into. The camera is no picture of the connection's until
    /// [`Self::show_own_camera`].
    pub(super) fn own_camera_feed(&mut self, identity: &str) -> VideoFeed {
        let frames = &self.frames;
        let own = self.own.get_or_insert_with(|| {
            let (id, feed) = frames.add(None);
            OwnCamera {
                picture: MediaPicture {
                    identity: identity.to_owned(),
                    kind: PictureKind::Camera,
                    id,
                },
                feed,
                captured: false,
            }
        });
        own.feed.clone()
    }

    /// Makes this device's camera, which is captured now, one of the
    /// connection's pictures.
    pub(super) fn show_own_camera(&mut self) {
        if let Some(own) = &mut self.own {
            own.captured = true;
        }
    }

    /// Ends the picture of this device's camera, which is no longer
    /// captured: its next start is a new picture.
    pub(super) fn hide_own_camera(&mut self) {
        if let Some(own) = self.own.take() {
            own.feed.clear();
            self.frames.remove(own.picture.id);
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
            let (id, feed) = self.frames.add(Some(publication));
            self.remote.insert(
                track_id,
                RemotePicture {
                    picture: MediaPicture { identity, kind, id },
                    _reader: Reader::start(track.rtc_track(), feed),
                },
            );
        }
        self.changed()
    }

    /// All the pictures, when they differ from the ones reported last.
    pub(super) fn changed(&mut self) -> Option<Vec<MediaPicture>> {
        let mut pictures: Vec<MediaPicture> = self
            .remote
            .values()
            .map(|remote| remote.picture.clone())
            .chain(
                self.own
                    .iter()
                    .filter(|own| own.captured)
                    .map(|own| own.picture.clone()),
            )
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
        let own = self.own.iter().map(|own| own.picture.id);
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
            let mut described = false;
            while let Some(frame) = frames.next().await {
                if !described {
                    described = true;
                    tracing::debug!(
                        width = frame.buffer.width(),
                        height = frame.buffer.height(),
                        buffer = ?frame.buffer.buffer_type(),
                        rotation = ?frame.rotation,
                        "a picture's first frame arrived"
                    );
                }
                if let Some(drawn) = drawn(frame, &stream) {
                    feed.show(drawn);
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
/// pixel buffer when the frame has an upright one in the format GPUI
/// draws, its I420 planes otherwise. A frame in another format is
/// converted to I420 first. `None` for a frame GPUI can't draw.
fn drawn(frame: BoxVideoFrame, stream: &VideoStream) -> Option<SurfaceSource> {
    let rotation = turn(frame.rotation);
    #[cfg(target_os = "macos")]
    if rotation == gpui::VideoRotation::None
        && let Some(surface) = frame
            .buffer
            .as_native()
            .and_then(NativeBuffer::retained_pixel_buffer)
            .and_then(SurfaceSource::drawable)
    {
        return Some(surface);
    }
    let planes = Planes::from(frame.buffer);
    match stream.frame(Arc::new(planes), YuvMatrix::default(), YuvRange::default(), rotation) {
        Ok(frame) => Some(frame.into()),
        Err(error) => {
            tracing::debug!(%error, "a picture's frame can't be drawn");
            None
        }
    }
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
        // Always I420: `from` made it so.
        let Some(buffer) = self.0.as_i420() else {
            return (&[], 0);
        };
        let (luma, blue, red) = buffer.data();
        let (luma_stride, blue_stride, red_stride) = buffer.strides();
        match index {
            0 => (luma, luma_stride),
            1 => (blue, blue_stride),
            _ => (red, red_stride),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use livekit::track::{TrackKind, TrackSource};
    use loaf_core::calls::PictureKind;

    use super::{ConnectionPictures, PictureFrames, picture_kind};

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

    #[test]
    fn this_devices_camera_is_a_new_picture_each_time_it_is_turned_on() {
        let frames = PictureFrames::default();
        let mut pictures = ConnectionPictures::new(frames.clone());
        drop(pictures.own_camera_feed("me"));
        pictures.show_own_camera();
        let first = pictures.changed().unwrap()[0].id;

        pictures.hide_own_camera();
        assert_eq!(pictures.changed(), Some(Vec::new()));
        assert!(frames.feed(first).is_none());

        drop(pictures.own_camera_feed("me"));
        pictures.show_own_camera();
        assert_ne!(pictures.changed().unwrap()[0].id, first);
    }

    #[test]
    fn each_picture_has_its_own_feed_until_it_ends() {
        let frames = PictureFrames::default();
        let (camera, _) = frames.add(None);
        let (screen, _) = frames.add(None);

        assert_ne!(camera, screen);
        assert!(frames.feed(camera).is_some());

        frames.remove(camera);

        assert!(frames.feed(camera).is_none());
        assert!(frames.feed(screen).is_some());
    }
}
