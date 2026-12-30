//! The images a room's messages show: each fetched once, at the size it
//! is drawn, and decoded off the main thread.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;

use core::mem;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, RenderImage, SharedString, Subscription, Task};
use image::{Frame, RgbaImage};
use loaf_core::timeline::{Image, ImageWanted, PixelSize};

use super::ShownRow;
use crate::bridge::ObservedTimeline;
use crate::messages;
use crate::ui::picture::{LARGEST, PictureState, fit};

/// The sides a blurred preview is drawn at; it is stretched to the box.
const PREVIEW_SIDE: u32 = 32;

/// The images of one room's messages, by message id.
pub struct Pictures {
    /// Fetches them.
    timeline: Entity<ObservedTimeline<ShownRow>>,
    /// The server they come from, as errors name it.
    server: SharedString,
    /// Each message's image as it stands, with what fetches it.
    kept: BTreeMap<SharedString, Kept>,
    /// Frees the window's copies of the images once these are dropped.
    _release: Subscription,
}

/// One message's image as it stands.
struct Kept {
    /// What it shows.
    state: PictureState,
    /// Fetches and decodes it; dropped with it.
    _loading: Task<()>,
}

/// Message `0`'s image changed what it shows.
pub struct Changed(pub SharedString);

impl EventEmitter<Changed> for Pictures {}

impl Pictures {
    /// The images `timeline` fetches from `server`.
    pub fn new(timeline: Entity<ObservedTimeline<ShownRow>>, server: SharedString, cx: &Context<Self>) -> Self {
        Self {
            timeline,
            server,
            kept: BTreeMap::new(),
            _release: cx.on_release(|this, cx| {
                for kept in mem::take(&mut this.kept).into_values() {
                    release(kept.state, cx);
                }
            }),
        }
    }

    /// What message `id`'s `image` shows now. The first ask starts its
    /// fetch, of a preview sized for a display `scale` times as dense as
    /// its pixels, and shows the sender's blurred preview meanwhile.
    pub fn state(&mut self, id: &SharedString, image: &Image, scale: f32, cx: &mut Context<Self>) -> PictureState {
        if let Some(kept) = self.kept.get(id) {
            return kept.state.clone();
        }
        let state = PictureState::Loading(image.blurhash.as_ref().and_then(|hash| blurred(hash.as_str())));
        let wanted = preview_size(image.size, scale).map_or(ImageWanted::Full, ImageWanted::Preview);
        let loading = load(self.timeline.read(cx), image, wanted, &self.server, cx);
        let named = id.clone();
        let loading = cx.spawn(async move |this, cx| {
            let state = loading.await;
            // A room already closed keeps no image.
            drop(this.update(cx, |this, cx| {
                if let Some(kept) = this.kept.get_mut(&named) {
                    release(mem::replace(&mut kept.state, state), cx);
                }
                cx.emit(Changed(named));
            }));
        });
        self.kept.insert(
            id.clone(),
            Kept {
                state: state.clone(),
                _loading: loading,
            },
        );
        state
    }

    /// What message `id`'s image shows, once asked for.
    pub fn shown(&self, id: &SharedString) -> Option<&PictureState> {
        self.kept.get(id).map(|kept| &kept.state)
    }
}

/// What `wanted` of `image` shows once `timeline` has fetched it from
/// `server` and it is decoded.
pub fn load(
    timeline: &ObservedTimeline<ShownRow>,
    image: &Image,
    wanted: ImageWanted,
    server: &SharedString,
    cx: &App,
) -> Task<PictureState> {
    let bytes = timeline.image(&image.media, wanted, cx);
    let (caption, server) = (image.caption.clone(), server.clone());
    cx.background_spawn(async move {
        match bytes.await {
            Ok(bytes) => decoded(&bytes).map_or_else(
                || PictureState::Failed(messages::image_undrawable(&caption).into()),
                PictureState::Shown,
            ),
            Err(error) => PictureState::Failed(messages::image_not_loaded(&caption, &server, &error).into()),
        }
    })
}

/// Frees the window's copy of what `state` draws. GPUI keeps an image it
/// has drawn until told to free it.
pub fn release(state: PictureState, cx: &mut App) {
    match state {
        PictureState::Loading(Some(image)) | PictureState::Shown(image) => cx.drop_image(image, None),
        PictureState::Loading(None) | PictureState::Failed(_) => {}
    }
}

/// The size in pixels of what `state` shows, once it has an image.
pub fn pixels_of(state: &PictureState) -> Option<(u32, u32)> {
    let PictureState::Shown(image) = state else {
        return None;
    };
    let size = image.size(0);
    Some((u32::try_from(size.width.0).ok()?, u32::try_from(size.height.0).ok()?))
}

/// The preview asked of the server for an image of `size`: its box, in
/// the pixels of a display `scale` times as dense. `None` at a scale no
/// display has.
#[expect(clippy::float_arithmetic, reason = "a box is float maths")]
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a box's side is a few thousand pixels at most"
)]
fn preview_size(size: Option<PixelSize>, scale: f32) -> Option<PixelSize> {
    let frame = fit(size.map(|size| (size.width(), size.height())), LARGEST);
    let dense = |length: f32| (length * scale).ceil() as u32;
    PixelSize::new(dense(f32::from(frame.width)), dense(f32::from(frame.height)))
}

/// `bytes` as an image GPUI draws, or `None` when they aren't one.
fn decoded(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    image::load_from_memory(bytes)
        .ok()
        .map(|image| drawable(image.into_rgba8()))
}

/// The blurred preview `hash` describes, or `None` when it describes
/// none.
fn blurred(hash: &str) -> Option<Arc<RenderImage>> {
    let pixels = blurhash::decode(hash, PREVIEW_SIDE, PREVIEW_SIDE, 1.0).ok()?;
    RgbaImage::from_raw(PREVIEW_SIDE, PREVIEW_SIDE, pixels).map(drawable)
}

/// `image` as GPUI draws it: blue, green, red, alpha.
fn drawable(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}

#[cfg(test)]
mod unit_tests {
    use std::io::Cursor;

    use image::ImageFormat;

    use super::*;

    #[test]
    fn bytes_of_an_image_decode_at_its_size() {
        let mut png = Vec::new();
        RgbaImage::new(4, 2)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let image = decoded(&png).unwrap();
        assert_eq!(pixels_of(&PictureState::Shown(image)), Some((4, 2)));
    }

    #[test]
    fn bytes_that_arent_an_image_dont_decode() {
        assert!(decoded(b"not an image").is_none());
    }

    #[test]
    fn a_blurhash_decodes_to_a_small_preview() {
        let preview = blurred("U09?g@Q7000ytlIUt7%M0Jr@?HxaNGIUbH%M").unwrap();
        assert_eq!(pixels_of(&PictureState::Shown(preview)), Some((32, 32)));
    }

    #[test]
    fn a_blurhash_that_doesnt_decode_gives_no_preview() {
        assert!(blurred("not a blurhash").is_none());
    }

    #[test]
    fn a_preview_is_asked_at_its_box_in_the_displays_pixels() {
        let size = PixelSize::new(1462, 1322);
        let preview = preview_size(size, 2.0).unwrap();
        assert_eq!((preview.width(), preview.height()), (708, 640));
    }
}
