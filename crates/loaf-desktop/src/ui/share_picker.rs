//! The design system's share picker: what can be shared, with a picture
//! of each, over the dimmed window.

use alloc::rc::Rc;
use alloc::sync::Arc;

use gpui::{
    AnchoredPositionMode, App, ClickEvent, FocusHandle, ImageSource, InteractiveElement as _, IntoElement,
    KeyDownEvent, ObjectFit, ParentElement as _, RenderImage, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, anchored, deferred, div, img, point, px,
};

use crate::messages;
use crate::ui::button::{Button, Size, Variant};
use crate::ui::heading::Heading;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{RADIUS_LG, RADIUS_MD, RADIUS_XL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6, SPACE_8, Scheme};

/// How much of the backdrop's ink shows.
const BACKDROP: f32 = 0.88;
/// How wide the panel is.
const WIDTH: f32 = 640.0;
/// How tall a screen's picture is.
const PICTURE_HEIGHT: f32 = 152.0;
/// How many screens sit in a row.
const COLUMNS: usize = 2;

/// What runs with the index of a screen.
type OnScreen = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// What cancelling runs.
type OnCancel = Rc<dyn Fn(&mut Window, &mut App)>;

/// A screen that can be shared.
#[derive(Clone)]
pub struct ScreenChoice {
    /// Its name.
    pub name: SharedString,
    /// The line under its name.
    pub detail: SharedString,
    /// A picture of it, once taken.
    pub picture: Option<Arc<RenderImage>>,
}

/// The picker, over the window.
#[derive(IntoElement)]
pub struct SharePicker {
    /// The screens.
    screens: Vec<ScreenChoice>,
    /// The index of the screen picked.
    picked: usize,
    /// Takes the keys while it shows.
    focus: FocusHandle,
    /// What a click or an arrow key runs with the screen it picks.
    on_pick: OnScreen,
    /// What Enter, the share button or a double click runs with the screen
    /// shared.
    on_share: OnScreen,
    /// What Escape, the close and cancel buttons and a click on the
    /// backdrop run.
    on_cancel: OnCancel,
}

impl SharePicker {
    /// A picker of `screens`, the one at `picked` picked; `focus` takes its
    /// keys.
    pub fn new(
        screens: Vec<ScreenChoice>,
        picked: usize,
        focus: FocusHandle,
        on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
        on_share: impl Fn(usize, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            screens,
            picked,
            focus,
            on_pick: Rc::new(on_pick),
            on_share: Rc::new(on_share),
            on_cancel: Rc::new(on_cancel),
        }
    }
}

/// The screen `key` moves the pick to from `picked`, among `count` in rows
/// of [`COLUMNS`]; `None` for a key that doesn't move it.
fn moved(key: &str, picked: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let to = match key {
        "left" => picked.checked_sub(1)?,
        "right" => picked.checked_add(1)?,
        "up" => picked.checked_sub(COLUMNS)?,
        "down" => picked.checked_add(COLUMNS)?,
        _ => return None,
    };
    (to <= last).then_some(to)
}

/// Screen `index`'s tile.
fn tile(
    index: usize,
    screen: ScreenChoice,
    is_picked: bool,
    on_pick: OnScreen,
    on_share: OnScreen,
    scheme: &Scheme,
) -> impl IntoElement {
    let picture = div()
        .h(px(PICTURE_HEIGHT))
        .w_full()
        .rounded(RADIUS_MD)
        .bg(scheme.surface_ink)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .children(screen.picture.map(|picture| {
            img(ImageSource::Render(picture))
                .size_full()
                .object_fit(ObjectFit::Contain)
        }));
    let name = screen.name.clone();
    div()
        .id(SharedString::from(format!("share picker screen {index}")))
        .debug_selector(move || format!("share picker screen {name}"))
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .p(SPACE_2)
        .rounded(RADIUS_LG)
        .border_2()
        .border_color(if is_picked {
            scheme.accent
        } else {
            gpui::transparent_black()
        })
        .cursor_pointer()
        .on_click(move |event: &ClickEvent, window, cx| {
            if event.click_count() >= 2 {
                on_share(index, window, cx);
            } else {
                on_pick(index, window, cx);
            }
        })
        .child(picture)
        .child(
            div()
                .child(Text::new(TextStyle::TitleSm, screen.name))
                .child(Text::new(TextStyle::BodySm, screen.detail).tone(Tone::Muted)),
        )
}

/// The title, with the button that closes the picker.
fn header(on_close: OnCancel) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(Heading::new(TextStyle::TitleLg, messages::SHARE_YOUR_SCREEN))
        .child(
            IconButton::new("share picker close", IconName::Close, messages::CLOSE)
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
}

/// The hint, and the buttons that cancel and share screen `picked` of
/// `count`.
fn footer(picked: usize, count: usize, on_cancel: OnCancel, on_share: OnScreen) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .pt(SPACE_1)
        .child(Text::new(TextStyle::BodySm, messages::DOUBLE_CLICK_SHARES).tone(Tone::Muted))
        .child(
            div()
                .flex()
                .gap(SPACE_2)
                .child(
                    Button::new("share picker cancel", messages::CANCEL)
                        .variant(Variant::Ghost)
                        .size(Size::Sm)
                        .on_click(move |_, window, cx| on_cancel(window, cx)),
                )
                .child(
                    Button::new("share picker share", messages::SHARE)
                        .size(Size::Sm)
                        .disabled(count == 0)
                        .on_click(move |_, window, cx| on_share(picked, window, cx)),
                ),
        )
}

impl RenderOnce for SharePicker {
    #[expect(clippy::arithmetic_side_effects, reason = "the window less its margins")]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let viewport = window.viewport_size();
        let (picked, count) = (self.picked, self.screens.len());
        let (on_key_pick, on_key_share, on_key_cancel) = (
            Rc::clone(&self.on_pick),
            Rc::clone(&self.on_share),
            Rc::clone(&self.on_cancel),
        );
        let on_backdrop = Rc::clone(&self.on_cancel);
        let header = header(Rc::clone(&self.on_cancel));
        let footer = footer(picked, count, Rc::clone(&self.on_cancel), Rc::clone(&self.on_share));
        let tiles = self.screens.into_iter().enumerate().map(|(index, screen)| {
            tile(
                index,
                screen,
                index == picked,
                Rc::clone(&self.on_pick),
                Rc::clone(&self.on_share),
                &scheme,
            )
        });
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Window)
                .position(point(px(0.0), px(0.0)))
                .child(
                    div()
                        .id("share picker")
                        .debug_selector(|| "share picker".to_owned())
                        .track_focus(&self.focus)
                        .on_key_down(move |event: &KeyDownEvent, window, cx| {
                            let key = event.keystroke.key.as_str();
                            match key {
                                "escape" => on_key_cancel(window, cx),
                                "enter" if count > 0 => on_key_share(picked, window, cx),
                                _ => {
                                    if let Some(to) = moved(key, picked, count) {
                                        on_key_pick(to, window, cx);
                                    }
                                }
                            }
                        })
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .bg(scheme.surface_ink.opacity(BACKDROP))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(move |_, window, cx| on_backdrop(window, cx))
                        // A click on the panel isn't one on the backdrop.
                        .child(
                            div()
                                .id("share picker panel")
                                .occlude()
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .w(px(WIDTH))
                                .max_w(viewport.width - SPACE_8 * 2.0)
                                .max_h(viewport.height - SPACE_8 * 2.0)
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(SPACE_4)
                                .p(SPACE_6)
                                .rounded(RADIUS_XL)
                                .bg(scheme.surface)
                                .shadow(vec![scheme.shadow_xl.into()])
                                .child(header)
                                .child(Text::new(TextStyle::Eyebrow, messages::SCREENS).tone(Tone::Muted))
                                .child(div().grid().grid_cols(2).gap(SPACE_3).children(tiles))
                                .child(footer),
                        ),
                ),
        )
        .with_priority(1)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn the_arrows_move_the_pick_along_rows_and_columns() {
        assert_eq!(moved("right", 0, 3), Some(1));
        assert_eq!(moved("left", 1, 3), Some(0));
        assert_eq!(moved("down", 0, 3), Some(2));
        assert_eq!(moved("up", 2, 3), Some(0));
    }

    #[test]
    fn the_pick_stays_on_the_screens() {
        assert_eq!(moved("left", 0, 3), None);
        assert_eq!(moved("right", 2, 3), None);
        assert_eq!(moved("down", 1, 3), None);
        assert_eq!(moved("up", 1, 3), None);
    }

    #[test]
    fn other_keys_leave_the_pick() {
        assert_eq!(moved("a", 0, 3), None);
    }
}
