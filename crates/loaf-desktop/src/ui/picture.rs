//! The design system's Picture: an image a message shows, in a box at its
//! shape, with what stands in for it while it loads or after it failed.

use alloc::rc::Rc;
use alloc::sync::Arc;

use gpui::{
    App, ImageSource, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Pixels, RenderImage,
    RenderOnce, SharedString, Size, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _, px, size,
};

use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{RADIUS_LG, SPACE_2, SPACE_3, Scheme};

/// The largest box a picture is drawn in.
pub const LARGEST: Size<Pixels> = size(px(400.0), px(320.0));
/// The box of a picture whose size isn't known.
const UNSIZED: Size<Pixels> = size(px(320.0), px(240.0));

/// What a picture shows.
#[derive(Clone)]
pub enum PictureState {
    /// It is loading; a preview stands in for it, when there is one.
    Loading(Option<Arc<RenderImage>>),
    /// The image.
    Shown(Arc<RenderImage>),
    /// It couldn't be shown, for this reason.
    Failed(SharedString),
}

impl PictureState {
    /// The word the state is named by in a picture's debug label.
    const fn word(&self) -> &'static str {
        match self {
            Self::Loading(_) => "loading",
            Self::Shown(_) => "shown",
            Self::Failed(_) => "failed",
        }
    }
}

/// What a click on a picture runs.
type OnClick = Rc<dyn Fn(&mut Window, &mut App)>;

/// An image in a message.
#[derive(Clone, IntoElement)]
pub struct Picture {
    /// What names it: its message's id.
    id: SharedString,
    /// Its box.
    frame: Size<Pixels>,
    /// What it shows.
    state: PictureState,
    /// What a click runs, once it shows.
    on_click: Option<OnClick>,
}

impl Picture {
    /// The picture of message `id`, drawn at `frame`, showing `state`.
    pub fn new(id: impl Into<SharedString>, frame: Size<Pixels>, state: PictureState) -> Self {
        Self {
            id: id.into(),
            frame,
            state,
            on_click: None,
        }
    }

    /// Runs `handler` when the picture is clicked while it shows.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

/// The box an image of `pixels` is drawn in: its shape, as large as it is
/// or shrunk to fit inside `largest`, never grown. An image whose size
/// isn't known gets a box of its own.
#[must_use]
#[expect(clippy::float_arithmetic, reason = "a box is float maths")]
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a side in pixels is far inside what an f32 holds exactly"
)]
pub fn fit(pixels: Option<(u32, u32)>, largest: Size<Pixels>) -> Size<Pixels> {
    let Some((width, height)) = pixels else {
        return UNSIZED;
    };
    let (width, height) = (width as f32, height as f32);
    let scale = (f32::from(largest.width) / width)
        .min(f32::from(largest.height) / height)
        .min(1.0);
    size(px((width * scale).round()), px((height * scale).round()))
}

impl RenderOnce for Picture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let id = self.id.clone();
        let word = self.state.word();
        let image_id = format!("picture image {}", self.id);
        let hovered = window.use_keyed_state(format!("picture hovered {}", self.id), cx, |_, _| false);
        // Under reduced motion an animated image plays only while pointed at.
        let playing = !cx.reduce_motion() || *hovered.read(cx);
        let image = |source: Arc<RenderImage>| {
            img(ImageSource::Render(source))
                // GPUI plays an image's frames only for an img with an id.
                .id(image_id)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .playing(playing)
        };
        let frame = div()
            .id(format!("picture {}", self.id))
            .debug_selector(move || format!("picture {id} {word}"))
            .on_hover(move |now, _, cx| {
                hovered.update(cx, |hovered, cx| {
                    *hovered = *now;
                    // Only reduced motion draws a hovered picture differently.
                    if cx.reduce_motion() {
                        cx.notify();
                    }
                });
            })
            .w(self.frame.width)
            .h(self.frame.height)
            .rounded(RADIUS_LG)
            .overflow_hidden()
            .bg(scheme.surface_sunken);
        match self.state {
            PictureState::Loading(preview) => frame.when_some(preview, |frame, preview| frame.child(image(preview))),
            PictureState::Shown(shown) => frame.child(image(shown)).when_some(self.on_click, |frame, on_click| {
                frame
                    .cursor_pointer()
                    .on_click(move |_, window, cx| on_click(window, cx))
            }),
            PictureState::Failed(why) => frame
                .h_auto()
                .px(SPACE_3)
                .py(SPACE_2)
                .child(Text::new(TextStyle::Body, why).tone(Tone::Muted)),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_wide_image_shrinks_to_the_largest_width() {
        assert_eq!(fit(Some((1600, 800)), LARGEST), size(px(400.0), px(200.0)));
    }

    #[test]
    fn a_tall_image_shrinks_to_the_largest_height() {
        assert_eq!(fit(Some((640, 1280)), LARGEST), size(px(160.0), px(320.0)));
    }

    #[test]
    fn a_small_image_keeps_its_size() {
        assert_eq!(fit(Some((48, 32)), LARGEST), size(px(48.0), px(32.0)));
    }

    #[test]
    fn an_image_of_no_known_size_gets_a_box_of_its_own() {
        assert_eq!(fit(None, LARGEST), UNSIZED);
    }
}
