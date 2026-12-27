//! The design system's Lightbox: one image over the whole window, on a
//! dimmed backdrop, with its caption under it.

use alloc::rc::Rc;

use gpui::{
    AnchoredPositionMode, App, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div, point, px,
};

use crate::ui::picture::{Picture, PictureState, fit};
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_3, SPACE_8, Scheme};

/// How much of the backdrop's ink shows.
const BACKDROP: f32 = 0.88;

/// What closing runs.
type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// An image shown alone over the window.
#[derive(IntoElement)]
pub struct Lightbox {
    /// What names it: the message's id.
    id: SharedString,
    /// Its caption.
    caption: SharedString,
    /// Its size in pixels, once known.
    pixels: Option<(u32, u32)>,
    /// What it shows.
    state: PictureState,
    /// Takes Escape while it shows.
    focus: FocusHandle,
    /// What Escape or a click on the backdrop runs.
    on_close: OnClose,
}

impl Lightbox {
    /// The image of message `id`, `caption`, `pixels` large when known,
    /// showing `state`; `focus` takes Escape, which runs `on_close`, as a
    /// click on the backdrop does.
    pub fn new(
        id: impl Into<SharedString>,
        caption: impl Into<SharedString>,
        pixels: Option<(u32, u32)>,
        state: PictureState,
        focus: FocusHandle,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            caption: caption.into(),
            pixels,
            state,
            focus,
            on_close: Rc::new(on_close),
        }
    }
}

impl RenderOnce for Lightbox {
    #[expect(clippy::arithmetic_side_effects, reason = "the window less its margins")]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let viewport = window.viewport_size();
        // Room for the caption under the image.
        let room = gpui::size(viewport.width - SPACE_8 * 2.0, viewport.height - SPACE_8 * 3.0);
        let frame = fit(self.pixels, room);
        let (on_key, on_click) = (Rc::clone(&self.on_close), self.on_close);
        let id = self.id.clone();
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Window)
                .position(point(px(0.0), px(0.0)))
                .child(
                    div()
                        .id(format!("lightbox {}", self.id))
                        .debug_selector(move || format!("lightbox {id}"))
                        .track_focus(&self.focus)
                        .on_key_down(move |event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                on_key(window, cx);
                            }
                        })
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .bg(scheme.surface_ink.opacity(BACKDROP))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(SPACE_3)
                        .on_click(move |_, window, cx| on_click(window, cx))
                        // A click on the image isn't one on the backdrop.
                        .child(
                            div()
                                .occlude()
                                .child(Picture::new(format!("{} full", self.id), frame, self.state)),
                        )
                        .child(Text::new(TextStyle::Body, self.caption).tone(Tone::OnInk)),
                ),
        )
        .with_priority(1)
    }
}
