//! The images a room's messages show: each fetched once, at the size it
//! is drawn, and decoded off the main thread.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;

use core::mem;
use core::time::Duration;
use std::io::Cursor;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, RenderImage, SharedString, Subscription, Task};
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder as _, Delay, Frame, ImageError, ImageFormat, RgbaImage};
use loaf_core::links::LoneLink;
use loaf_core::settings::LinkPreviews;
use loaf_core::timeline::{Image, ImageWanted, PixelSize};

use super::ShownRow;
use crate::bridge::{Bridge, ObservedSettings, ObservedTimeline};
use crate::messages;
use crate::ui::picture::{LARGEST, PictureState, fit};

/// The most bytes of pixels an animation's frames hold together: each
/// frame is kept whole, and GPUI uploads each one it draws.
const LARGEST_ANIMATION: usize = 256 << 20;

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
    /// Each link-only message's preview as it stands, with what fetches it.
    links: BTreeMap<SharedString, KeptLink>,
    /// Whether link previews were on when `links` were asked for.
    previews: LinkPreviews,
    /// The settings as kept, followed while these are.
    _settings: Entity<ObservedSettings>,
    /// Asks for the links again when the preview setting changes.
    _following: Subscription,
    /// Frees the window's copies of the images once these are dropped.
    _release: Subscription,
}

/// One message's image as it stands.
struct Kept {
    /// What it shows.
    state: PictureState,
    /// Whether it is fetched as its whole file.
    whole: bool,
    /// Fetches and decodes it; dropped with it.
    _loading: Task<()>,
}

/// What a link-only message shows.
#[derive(Clone)]
pub enum LinkShown {
    /// The image its page offers, as it stands, with its size when the
    /// page gives one.
    Picture {
        /// The image as it stands.
        state: PictureState,
        /// Its size, as the page gives it.
        size: Option<PixelSize>,
    },
    /// The link's words, with why it isn't previewed when that's a failure.
    Words(Option<SharedString>),
}

/// One link-only message's preview as it stands.
struct KeptLink {
    /// What it shows.
    shown: LinkShown,
    /// Fetches and decodes it; dropped with it.
    _loading: Task<()>,
}

/// Message `0`'s image changed what it shows.
pub struct Changed(pub SharedString);

impl EventEmitter<Changed> for Pictures {}

impl Pictures {
    /// The images `timeline` fetches from `server`.
    pub fn new(timeline: Entity<ObservedTimeline<ShownRow>>, server: SharedString, cx: &mut Context<Self>) -> Self {
        let core = Arc::clone(cx.global::<Bridge>().core());
        let settings = Bridge::observe_settings(core.settings(), cx);
        let previews = settings.read(cx).settings().link_previews();
        Self {
            timeline,
            server,
            kept: BTreeMap::new(),
            links: BTreeMap::new(),
            previews,
            _following: cx.observe(&settings, |this, settings, cx| {
                let previews = settings.read(cx).settings().link_previews();
                if previews != this.previews {
                    this.previews = previews;
                    this.forget_links(cx);
                }
            }),
            _settings: settings,
            _release: cx.on_release(|this, cx| {
                for kept in mem::take(&mut this.kept).into_values() {
                    release(kept.state, cx);
                }
                for kept in mem::take(&mut this.links).into_values() {
                    if let LinkShown::Picture { state, size: _ } = kept.shown {
                        release(state, cx);
                    }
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
        let whole = matches!(wanted, ImageWanted::Full) || image.media.preview_is_full();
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
                whole,
                _loading: loading,
            },
        );
        state
    }

    /// Drops every link's preview, so each is asked for again as drawn.
    fn forget_links(&mut self, cx: &mut Context<Self>) {
        for (id, kept) in mem::take(&mut self.links) {
            if let LinkShown::Picture { state, size: _ } = kept.shown {
                release(state, cx);
            }
            cx.emit(Changed(id));
        }
    }

    /// What link-only message `id`, linking to `link`, shows now. The
    /// first ask starts the preview's fetch.
    /// The link's words show while its page is fetched, then a box at the
    /// page's image size, when it gives one, while the image is.
    pub fn link_state(&mut self, id: &SharedString, link: &LoneLink, cx: &mut Context<Self>) -> LinkShown {
        if let Some(kept) = self.links.get(id) {
            return kept.shown.clone();
        }
        let shown = LinkShown::Words(None);
        let page = cx.global::<Bridge>().core().links().page(link);
        let (named, host) = (id.clone(), link.host().to_owned());
        let loading = cx.spawn(async move |this, cx| {
            let image = match cx.background_spawn(page).await {
                Ok(image) => image,
                Err(error) => {
                    let why = messages::link_not_previewed(&host, &error).map(SharedString::from);
                    drop(this.update(cx, |this, cx| this.show_link(named, LinkShown::Words(why), cx)));
                    return;
                }
            };
            let size = image.size;
            // A room already closed fetches no image.
            let Ok(file) = this.update(cx, |this, cx| {
                if size.is_some() {
                    let loading = LinkShown::Picture {
                        state: PictureState::Loading(None),
                        size,
                    };
                    this.show_link(named.clone(), loading, cx);
                }
                cx.global::<Bridge>().core().links().image(&image)
            }) else {
                return;
            };
            let shown = cx
                .background_spawn(async move {
                    match file.await {
                        Ok(bytes) => drawn_link(&bytes, &host, size),
                        Err(error) => {
                            LinkShown::Words(messages::link_not_previewed(&host, &error).map(SharedString::from))
                        }
                    }
                })
                .await;
            drop(this.update(cx, |this, cx| this.show_link(named, shown, cx)));
        });
        self.links.insert(
            id.clone(),
            KeptLink {
                shown: shown.clone(),
                _loading: loading,
            },
        );
        shown
    }

    /// Has link-only message `id` show `shown`, freeing what it showed.
    fn show_link(&mut self, id: SharedString, shown: LinkShown, cx: &mut Context<Self>) {
        if let Some(kept) = self.links.get_mut(&id)
            && let LinkShown::Picture { state, size: _ } = mem::replace(&mut kept.shown, shown)
        {
            release(state, cx);
        }
        cx.emit(Changed(id));
    }

    /// Message `id`'s whole file, once it shows here: an image's, or a
    /// link's preview, which is always whole.
    pub fn whole(&self, id: &SharedString) -> Option<Arc<RenderImage>> {
        let state = match (self.kept.get(id), self.links.get(id)) {
            (Some(kept), _) if kept.whole => &kept.state,
            (
                _,
                Some(KeptLink {
                    shown: LinkShown::Picture { state, size: _ },
                    _loading: _,
                }),
            ) => state,
            _ => return None,
        };
        match state {
            PictureState::Shown(image) => Some(Arc::clone(image)),
            PictureState::Loading(_) | PictureState::Failed(_) => None,
        }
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
            Ok(bytes) => match decoded(&bytes) {
                Ok(image) => PictureState::Shown(image),
                Err(Undecoded::NotAnImage) => PictureState::Failed(messages::image_undrawable(&caption).into()),
                Err(Undecoded::TooBig) => PictureState::Failed(messages::image_too_big(&caption).into()),
            },
            Err(error) => PictureState::Failed(messages::image_not_loaded(&caption, &server, &error).into()),
        }
    })
}

/// What a link from `host` shows once its image `bytes`, of `size` as the
/// page gives it, are decoded.
fn drawn_link(bytes: &[u8], host: &str, size: Option<PixelSize>) -> LinkShown {
    let image = format!("{host}'s image");
    match decoded(bytes) {
        Ok(drawn) => LinkShown::Picture {
            state: PictureState::Shown(drawn),
            size,
        },
        Err(Undecoded::NotAnImage) => LinkShown::Words(Some(messages::image_undrawable(&image).into())),
        Err(Undecoded::TooBig) => LinkShown::Words(Some(messages::image_too_big(&image).into())),
    }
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

/// `bytes` as an image GPUI draws.
///
/// # Errors
///
/// They aren't an image, or it is too big to hold.
fn decoded(bytes: &[u8]) -> Result<Arc<RenderImage>, Undecoded> {
    decoded_within(bytes, LARGEST_ANIMATION)
}

/// `bytes` as an image GPUI draws, every frame of a GIF with its delay,
/// whose frames hold at most `largest` bytes of pixels together.
///
/// # Errors
///
/// They aren't an image, or it is too big to hold.
fn decoded_within(bytes: &[u8], largest: usize) -> Result<Arc<RenderImage>, Undecoded> {
    if image::guess_format(bytes).ok() != Some(ImageFormat::Gif) {
        return image::load_from_memory(bytes)
            .map(|image| drawable(image.into_rgba8()))
            .map_err(Undecoded::from);
    }
    let mut frames = Vec::new();
    let mut held: usize = 0;
    for frame in GifDecoder::new(Cursor::new(bytes))?.into_frames() {
        let frame = frame?;
        held = held.saturating_add(frame.buffer().len());
        if held > largest {
            return Err(Undecoded::TooBig);
        }
        let (left, top, delay) = (frame.left(), frame.top(), played_delay(frame.delay()));
        let mut buffer = frame.into_buffer();
        bgra(&mut buffer);
        frames.push(Frame::from_parts(buffer, left, top, delay));
    }
    if frames.is_empty() {
        return Err(Undecoded::NotAnImage);
    }
    Ok(Arc::new(RenderImage::new(frames)))
}

/// How long a GIF frame of `delay` shows. Browsers show a frame of 10 ms
/// or less for 100 ms, and GIFs are made to their pace.
fn played_delay(delay: Delay) -> Delay {
    if Duration::from(delay) <= SHORTEST_FRAME {
        Delay::from_saturating_duration(DEFAULT_FRAME)
    } else {
        delay
    }
}

/// The longest frame delay browsers take to mean "no delay given".
const SHORTEST_FRAME: Duration = Duration::from_millis(10);

/// How long browsers show a frame given no delay.
const DEFAULT_FRAME: Duration = Duration::from_millis(100);

/// Why bytes fetched for an image don't draw.
#[derive(Debug, PartialEq, Eq)]
enum Undecoded {
    /// They aren't an image Loaf decodes.
    NotAnImage,
    /// Its pixels need more memory than Loaf gives one image.
    TooBig,
}

impl From<ImageError> for Undecoded {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::Limits(_) => Self::TooBig,
            ImageError::Decoding(_)
            | ImageError::Encoding(_)
            | ImageError::Parameter(_)
            | ImageError::Unsupported(_)
            | ImageError::IoError(_) => Self::NotAnImage,
        }
    }
}

/// The blurred preview `hash` describes, or `None` when it describes
/// none.
fn blurred(hash: &str) -> Option<Arc<RenderImage>> {
    let pixels = blurhash::decode(hash, PREVIEW_SIDE, PREVIEW_SIDE, 1.0).ok()?;
    RgbaImage::from_raw(PREVIEW_SIDE, PREVIEW_SIDE, pixels).map(drawable)
}

/// `image` as GPUI draws it.
fn drawable(mut image: RgbaImage) -> Arc<RenderImage> {
    bgra(&mut image);
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}

/// Puts `image`'s pixels in the order GPUI draws: blue, green, red,
/// alpha.
fn bgra(image: &mut RgbaImage) {
    for pixel in image.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

#[cfg(test)]
mod unit_tests {
    use core::iter::repeat_n;

    use image::codecs::gif::GifEncoder;

    use super::*;

    /// A GIF of `frames` frames, four pixels by two, each shown for
    /// `millis` milliseconds.
    fn gif(frames: usize, millis: u32) -> Vec<u8> {
        let mut gif = Vec::new();
        let delay = Delay::from_numer_denom_ms(millis, 1);
        let frames = repeat_n(Frame::from_parts(RgbaImage::new(4, 2), 0, 0, delay), frames);
        GifEncoder::new(&mut gif).encode_frames(frames).unwrap();
        gif
    }

    #[test]
    fn bytes_of_an_image_decode_at_its_size() {
        let mut png = Vec::new();
        RgbaImage::new(4, 2)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let image = decoded(&png).unwrap();
        assert_eq!(image.frame_count(), 1);
        assert_eq!(pixels_of(&PictureState::Shown(image)), Some((4, 2)));
    }

    #[test]
    fn a_gif_decodes_every_frame_with_its_delay() {
        let image = decoded(&gif(2, 100)).unwrap();
        assert_eq!(image.frame_count(), 2);
        assert_eq!(image.delay(1), Delay::from_numer_denom_ms(100, 1));
        assert_eq!(pixels_of(&PictureState::Shown(image)), Some((4, 2)));
    }

    #[test]
    fn a_gif_frame_of_ten_ms_or_less_shows_for_a_tenth_of_a_second() {
        for millis in [0, 10] {
            let image = decoded(&gif(2, millis)).unwrap();
            assert_eq!(image.delay(0), Delay::from_numer_denom_ms(100, 1), "{millis} ms");
        }
        let image = decoded(&gif(2, 20)).unwrap();
        assert_eq!(image.delay(0), Delay::from_numer_denom_ms(20, 1));
    }

    #[test]
    fn a_gif_whose_frames_dont_fit_is_too_big() {
        // Each frame is 32 bytes of pixels.
        assert_eq!(decoded_within(&gif(2, 100), 40).unwrap_err(), Undecoded::TooBig);
        decoded_within(&gif(2, 100), 64).unwrap();
    }

    #[test]
    fn bytes_that_arent_an_image_dont_decode() {
        assert_eq!(decoded(b"not an image").unwrap_err(), Undecoded::NotAnImage);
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
