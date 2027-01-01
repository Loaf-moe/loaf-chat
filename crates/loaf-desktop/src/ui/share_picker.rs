//! The design system's share picker: what can be shared, with a picture
//! of each, over the dimmed window.

use alloc::rc::Rc;
use alloc::sync::Arc;

use gpui::{
    AnchoredPositionMode, AnyElement, App, ClickEvent, Div, FocusHandle, ImageSource, InteractiveElement as _,
    IntoElement, KeyDownEvent, ObjectFit, ParentElement as _, RenderImage, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, anchored, deferred, div, img, point, px,
};
use gpui_component::Icon;

use crate::messages;
use crate::ui::badge::Badge;
use crate::ui::button::{Button, Size, Variant};
use crate::ui::heading::Heading;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{
    RADIUS_LG, RADIUS_MD, RADIUS_SM, RADIUS_XL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6, SPACE_8, Scheme,
};

/// How much of the backdrop's ink shows.
const BACKDROP: f32 = 0.88;
/// How wide the panel is.
const WIDTH: f32 = 640.0;
/// How tall a screen's picture is.
const PICTURE_HEIGHT: f32 = 152.0;
/// How tall a window's picture is.
const WINDOW_PICTURE_HEIGHT: f32 = 96.0;
/// The side of a window's icon.
const ICON: f32 = 16.0;
/// The side of the focused window's mark in its picture's place.
const FOCUSED_ICON: f32 = 28.0;
/// How many screens sit in a row.
const COLUMNS: usize = 2;
/// How many windows sit in a row.
const WINDOW_COLUMNS: usize = 3;

/// What runs with a choice.
type OnChoice = Rc<dyn Fn(Choice, &mut Window, &mut App)>;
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

/// A window that can be shared.
#[derive(Clone)]
pub struct WindowChoice {
    /// Its title.
    pub title: SharedString,
    /// Its icon, when it has one.
    pub icon: Option<Arc<RenderImage>>,
    /// Where it is when it isn't on screen, such as "on workspace 4".
    pub away: Option<SharedString>,
    /// A picture of it, once taken.
    pub picture: Option<Arc<RenderImage>>,
}

/// The picker, over the window.
#[derive(IntoElement)]
pub struct SharePicker {
    /// The screens.
    screens: Vec<ScreenChoice>,
    /// The windows.
    windows: Vec<WindowChoice>,
    /// What is picked.
    picked: Choice,
    /// Takes the keys while it shows.
    focus: FocusHandle,
    /// What a click or an arrow key runs with what it picks.
    on_pick: OnChoice,
    /// What Enter, the share button or a double click runs with what is
    /// shared.
    on_share: OnChoice,
    /// What Escape, the close and cancel buttons and a click on the
    /// backdrop run.
    on_cancel: OnCancel,
}

impl SharePicker {
    /// A picker of `screens` and `windows`, `picked` picked; `focus` takes
    /// its keys.
    pub fn new(
        screens: Vec<ScreenChoice>,
        windows: Vec<WindowChoice>,
        picked: Choice,
        focus: FocusHandle,
        on_pick: impl Fn(Choice, &mut Window, &mut App) + 'static,
        on_share: impl Fn(Choice, &mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            screens,
            windows,
            picked,
            focus,
            on_pick: Rc::new(on_pick),
            on_share: Rc::new(on_share),
            on_cancel: Rc::new(on_cancel),
        }
    }
}

/// What is picked: a screen or a window, by its index in its group, or
/// whichever window is focused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The screen at this index.
    Screen(usize),
    /// Whichever window is focused, first among the windows.
    Focused,
    /// The window at this index.
    Window(usize),
}

/// The choice `key` moves the pick to from `picked`, among `screens` in
/// rows of [`COLUMNS`] and then the focused window and `windows` in rows
/// of [`WINDOW_COLUMNS`]; `None` for a key that doesn't move it.
fn moved(key: &str, picked: Choice, screens: usize, windows: usize) -> Option<Choice> {
    // The focused window's tile is the windows grid's first.
    let (index, count, columns) = match picked {
        Choice::Screen(index) => (index, screens, COLUMNS),
        Choice::Focused => (0, windows.checked_add(1)?, WINDOW_COLUMNS),
        Choice::Window(index) => (index.checked_add(1)?, windows.checked_add(1)?, WINDOW_COLUMNS),
    };
    let in_windows = |to: usize| to.checked_sub(1).map_or(Choice::Focused, Choice::Window);
    let in_group = |to: usize| match picked {
        Choice::Screen(_) => Choice::Screen(to),
        Choice::Focused | Choice::Window(_) => in_windows(to),
    };
    let last = count.checked_sub(1)?;
    let row = index.checked_div(columns)?;
    let column = index.checked_rem(columns)?;
    match key {
        "left" => index.checked_sub(1).map(in_group),
        "right" => index.checked_add(1).filter(|to| *to <= last).map(in_group),
        "down" if row < last.checked_div(columns)? => Some(in_group(index.checked_add(columns)?.min(last))),
        "down" => match picked {
            Choice::Screen(_) => Some(in_windows(column.min(windows))),
            Choice::Focused | Choice::Window(_) => None,
        },
        "up" if row > 0 => index.checked_sub(columns).map(in_group),
        "up" => match picked {
            Choice::Focused | Choice::Window(_) => {
                let last_screen = screens.checked_sub(1)?;
                let row_start = last_screen.checked_div(COLUMNS)?.checked_mul(COLUMNS)?;
                Some(Choice::Screen(row_start.checked_add(column)?.min(last_screen)))
            }
            Choice::Screen(_) => None,
        },
        _ => None,
    }
}

/// A tile's frame: picked or not, picking on a click and sharing on a
/// double click.
fn tile_frame(
    id: SharedString,
    label: SharedString,
    choice: Choice,
    is_picked: bool,
    on_pick: OnChoice,
    on_share: OnChoice,
    scheme: &Scheme,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || label.to_string())
        .flex()
        .flex_col()
        .min_w_0()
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
                on_share(choice, window, cx);
            } else {
                on_pick(choice, window, cx);
            }
        })
}

/// A picture of something shared, `height` tall, or its empty well.
fn picture_well(picture: Option<Arc<RenderImage>>, height: f32, scheme: &Scheme) -> Div {
    div()
        .relative()
        .h(px(height))
        .w_full()
        .rounded(RADIUS_MD)
        .bg(scheme.surface_ink)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .children(picture.map(|picture| {
            img(ImageSource::Render(picture))
                .size_full()
                .object_fit(ObjectFit::Contain)
        }))
}

/// Screen `index`'s tile.
fn screen_tile(
    index: usize,
    screen: ScreenChoice,
    is_picked: bool,
    on_pick: OnChoice,
    on_share: OnChoice,
    scheme: &Scheme,
) -> impl IntoElement {
    let id = SharedString::from(format!("share picker screen {index}"));
    let label = SharedString::from(format!("share picker screen {}", screen.name));
    tile_frame(id, label, Choice::Screen(index), is_picked, on_pick, on_share, scheme)
        .gap(SPACE_2)
        .p(SPACE_2)
        .child(picture_well(screen.picture, PICTURE_HEIGHT, scheme))
        .child(
            div()
                .child(Text::new(TextStyle::TitleSm, screen.name))
                .child(Text::new(TextStyle::BodySm, screen.detail).tone(Tone::Muted)),
        )
}

/// The tile of whichever window is focused.
fn focused_tile(is_picked: bool, on_pick: OnChoice, on_share: OnChoice, scheme: &Scheme) -> impl IntoElement {
    let label = SharedString::from(format!("share picker focused window {}", messages::THE_FOCUSED_WINDOW));
    tile_frame(
        "share picker focused window".into(),
        label,
        Choice::Focused,
        is_picked,
        on_pick,
        on_share,
        scheme,
    )
    .gap(SPACE_1)
    .p(px(6.0))
    .child(
        picture_well(None, WINDOW_PICTURE_HEIGHT, scheme).child(
            Icon::new(IconName::LocateFixed)
                .size(px(FOCUSED_ICON))
                .text_color(scheme.ink_muted),
        ),
    )
    .child(
        div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(Text::new(TextStyle::Label, messages::THE_FOCUSED_WINDOW)),
    )
}

/// Window `index`'s tile.
fn window_tile(
    index: usize,
    window: WindowChoice,
    is_picked: bool,
    on_pick: OnChoice,
    on_share: OnChoice,
    scheme: &Scheme,
) -> impl IntoElement {
    // Titles repeat, as two terminals' do: the id is the place.
    let id = SharedString::from(format!("share picker window {index}"));
    let label = SharedString::from(format!("share picker window {}", window.title));
    let away_label = format!("{label} away");
    let icon = div()
        .size(px(ICON))
        .flex_none()
        .rounded(RADIUS_SM)
        .overflow_hidden()
        .children(window.icon.map(|icon| {
            img(ImageSource::Render(icon))
                .size_full()
                .object_fit(ObjectFit::Contain)
        }));
    tile_frame(id, label, Choice::Window(index), is_picked, on_pick, on_share, scheme)
        .gap(SPACE_1)
        .p(px(6.0))
        .child(
            picture_well(window.picture, WINDOW_PICTURE_HEIGHT, scheme).children(window.away.map(|away| {
                let label = format!("{away_label} {away}");
                div()
                    .debug_selector(move || label)
                    .absolute()
                    .left(px(6.0))
                    .bottom(px(6.0))
                    .child(Badge::new(away).small(true))
            })),
        )
        .child(
            div().flex().items_center().gap(px(6.0)).min_w_0().child(icon).child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(Text::new(TextStyle::Label, window.title)),
            ),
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

/// The hint, and the buttons that cancel and share `picked`.
fn footer(picked: Choice, on_cancel: OnCancel, on_share: OnChoice) -> impl IntoElement {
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
                        .on_click(move |_, window, cx| on_share(picked, window, cx)),
                ),
        )
}

/// The windows group's grid, the focused window's tile first, and what
/// it says when there are no other windows.
fn windows_grid(focused: impl IntoElement, tiles: Vec<AnyElement>, scheme: &Scheme) -> impl IntoElement {
    let none_open = tiles.is_empty().then(|| {
        div()
            .debug_selector(|| "share picker no windows".to_owned())
            .p(SPACE_4)
            .rounded(RADIUS_LG)
            .border_1()
            .border_dashed()
            .border_color(scheme.border)
            .flex()
            .justify_center()
            .child(Text::new(TextStyle::BodySm, messages::NO_OTHER_WINDOWS).tone(Tone::Muted))
    });
    div()
        .flex()
        .flex_col()
        .gap(SPACE_3)
        .child(
            div()
                .grid()
                .grid_cols(u16::try_from(WINDOW_COLUMNS).unwrap_or(u16::MAX))
                .gap(SPACE_3)
                .child(focused)
                .children(tiles),
        )
        .children(none_open)
}

impl RenderOnce for SharePicker {
    #[expect(clippy::arithmetic_side_effects, reason = "the window less its margins")]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let viewport = window.viewport_size();
        let (picked, screens, windows) = (self.picked, self.screens.len(), self.windows.len());
        let (on_key_pick, on_key_share, on_key_cancel) = (
            Rc::clone(&self.on_pick),
            Rc::clone(&self.on_share),
            Rc::clone(&self.on_cancel),
        );
        let on_backdrop = Rc::clone(&self.on_cancel);
        let header = header(Rc::clone(&self.on_cancel));
        let footer = footer(picked, Rc::clone(&self.on_cancel), Rc::clone(&self.on_share));
        let focused = focused_tile(
            picked == Choice::Focused,
            Rc::clone(&self.on_pick),
            Rc::clone(&self.on_share),
            &scheme,
        );
        let screen_tiles = self.screens.into_iter().enumerate().map(|(index, screen)| {
            screen_tile(
                index,
                screen,
                picked == Choice::Screen(index),
                Rc::clone(&self.on_pick),
                Rc::clone(&self.on_share),
                &scheme,
            )
        });
        let window_tiles = self
            .windows
            .into_iter()
            .enumerate()
            .map(|(index, shown)| {
                window_tile(
                    index,
                    shown,
                    picked == Choice::Window(index),
                    Rc::clone(&self.on_pick),
                    Rc::clone(&self.on_share),
                    &scheme,
                )
                .into_any_element()
            })
            .collect();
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
                                "enter" => on_key_share(picked, window, cx),
                                _ => {
                                    if let Some(to) = moved(key, picked, screens, windows) {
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
                                .child(div().grid().grid_cols(2).gap(SPACE_3).children(screen_tiles))
                                .child(Text::new(TextStyle::Eyebrow, messages::WINDOWS).tone(Tone::Muted))
                                .child(windows_grid(focused, window_tiles, &scheme))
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

    use Choice::{Focused, Screen, Window};

    #[test]
    fn the_arrows_move_the_pick_along_a_groups_rows_and_columns() {
        assert_eq!(moved("right", Screen(0), 3, 0), Some(Screen(1)));
        assert_eq!(moved("left", Screen(1), 3, 0), Some(Screen(0)));
        assert_eq!(moved("down", Screen(0), 3, 0), Some(Screen(2)));
        assert_eq!(moved("up", Screen(2), 3, 0), Some(Screen(0)));
        assert_eq!(moved("down", Window(0), 2, 5), Some(Window(3)));
        assert_eq!(moved("right", Window(3), 2, 5), Some(Window(4)));
    }

    #[test]
    fn the_focused_window_comes_before_the_first_window() {
        assert_eq!(moved("right", Focused, 2, 5), Some(Window(0)));
        assert_eq!(moved("left", Window(0), 2, 5), Some(Focused));
        assert_eq!(moved("up", Window(2), 2, 5), Some(Focused));
    }

    #[test]
    fn down_onto_a_shorter_row_takes_its_last() {
        assert_eq!(moved("down", Screen(1), 3, 0), Some(Screen(2)));
        assert_eq!(moved("down", Window(1), 1, 3), Some(Window(2)));
    }

    #[test]
    fn down_from_the_last_screen_row_goes_to_the_windows() {
        assert_eq!(moved("down", Screen(1), 2, 5), Some(Window(0)));
        assert_eq!(moved("down", Screen(0), 1, 5), Some(Focused));
    }

    #[test]
    fn down_into_fewer_windows_takes_the_last() {
        assert_eq!(moved("down", Screen(1), 2, 0), Some(Focused));
    }

    #[test]
    fn up_from_the_first_window_row_goes_to_the_last_screen_row() {
        assert_eq!(moved("up", Focused, 3, 5), Some(Screen(2)));
        assert_eq!(moved("up", Window(1), 2, 5), Some(Screen(1)));
        assert_eq!(moved("up", Window(0), 3, 5), Some(Screen(2)));
    }

    #[test]
    fn the_pick_stays_inside_the_picker() {
        assert_eq!(moved("left", Screen(0), 3, 2), None);
        assert_eq!(moved("right", Screen(2), 3, 2), None);
        assert_eq!(moved("right", Window(1), 3, 2), None);
        assert_eq!(moved("down", Window(0), 3, 2), None);
        assert_eq!(moved("down", Focused, 3, 0), None);
        assert_eq!(moved("up", Screen(1), 2, 3), None);
    }

    #[test]
    fn left_and_right_stay_in_their_group() {
        assert_eq!(moved("right", Screen(1), 2, 3), None);
        assert_eq!(moved("left", Focused, 2, 3), None);
    }

    #[test]
    fn other_keys_leave_the_pick() {
        assert_eq!(moved("a", Screen(0), 3, 3), None);
    }
}
