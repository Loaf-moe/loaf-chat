//! The design system's Video grid: the people in a voice channel's call
//! once anyone sends a camera or a screen share.

use alloc::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, FontWeight, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, RenderOnce, SharedString, Size, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, size,
};
use gpui_component::ElementExt as _;

use crate::ui::avatar::{Avatar, AvatarSize};
pub use crate::ui::people_grid::GridPerson;
use crate::ui::popover::Anchoring;
use crate::ui::text::TextStyle;
use crate::ui::theme::{SPACE_2, SPACE_4};
use crate::ui::video::{Fit, VideoFeed};
use crate::ui::video_tile::{TilePlace, VideoTile};

/// How wide the column beside the tiles is.
const COLUMN_WIDTH: Pixels = px(88.0);

/// A picture the grid shows.
pub struct GridTile {
    /// Names the tile: what a right-click on it reports.
    pub id: SharedString,
    /// The user id of who sends it, which picks their avatar's colours.
    pub person: SharedString,
    /// What the tile reads: the person's name, or whose screen it is.
    pub name: SharedString,
    /// The picture's frames.
    pub feed: VideoFeed,
    /// How the picture sits in the tile.
    pub fit: Fit,
    /// Whether the picture is flipped left to right.
    pub mirrored: bool,
    /// How loud the person is, 0 to 100, while they speak.
    pub speaking: Option<u8>,
    /// Whether the person's microphone is off.
    pub muted: bool,
}

impl GridTile {
    /// The tile as it is drawn at `place`.
    fn draw(self, place: TilePlace) -> VideoTile {
        VideoTile::new(self.id, self.person, self.name, self.feed)
            .fit(self.fit)
            .mirrored(self.mirrored)
            .speaking(self.speaking)
            .muted(self.muted)
            .place(place)
    }
}

/// Someone in the column beside the tiles.
pub enum ColumnEntry {
    /// Someone who sends no picture: their avatar over their name.
    Person(GridPerson),
    /// Someone on video beside a screen share: a small tile over their
    /// name.
    Tile(GridTile),
}

/// What the tile area holds.
enum Shown {
    /// Everyone on video, each a tile of one size.
    Tiles(Vec<GridTile>),
    /// A screen share, alone.
    Stage(GridTile),
}

/// What a right-click on a tile runs, with the tile's id and where the
/// pointer is in the window.
type OnSecondaryClick = Rc<dyn Fn(&SharedString, Point<Pixels>, &mut Window, &mut App)>;

/// The pictures of a call, with the people who send none in a column at
/// the right. It fills the pane it is put in.
#[derive(IntoElement)]
pub struct VideoGrid {
    /// What the tile area holds.
    shown: Shown,
    /// The people in the column, in order.
    column: Vec<ColumnEntry>,
    /// What a right-click on a tile runs.
    on_secondary_click: Option<OnSecondaryClick>,
    /// What a right-click on a person in the column runs, with their user
    /// id.
    on_person_secondary_click: Option<OnSecondaryClick>,
    /// Where in the window something floats, and what anchors it there.
    anchored: Option<(Point<Pixels>, Anchoring)>,
}

impl VideoGrid {
    /// `tiles` in the order their people joined, all one size, with the
    /// people who send no picture in `column`.
    #[must_use]
    pub fn tiles(tiles: Vec<GridTile>, column: Vec<ColumnEntry>) -> Self {
        Self {
            shown: Shown::Tiles(tiles),
            column,
            on_secondary_click: None,
            on_person_secondary_click: None,
            anchored: None,
        }
    }

    /// The screen share `share` over the whole tile area, with everyone in
    /// `column`, the sharer first.
    #[must_use]
    pub fn stage(share: GridTile, column: Vec<ColumnEntry>) -> Self {
        Self {
            shown: Shown::Stage(share),
            column,
            on_secondary_click: None,
            on_person_secondary_click: None,
            anchored: None,
        }
    }

    /// Runs `handler` with the id of a tile that is right-clicked and
    /// where the pointer is in the window.
    #[must_use]
    pub fn on_secondary_click(
        mut self,
        handler: impl Fn(&SharedString, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Runs `handler` with the user id of a person in the column who is
    /// right-clicked and where the pointer is in the window.
    #[must_use]
    pub fn on_person_secondary_click(
        mut self,
        handler: impl Fn(&SharedString, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_person_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Makes `point` of the window the anchor of what `anchoring` floats
    /// there.
    #[must_use]
    pub fn anchor(mut self, point: Point<Pixels>, anchoring: Anchoring) -> Self {
        self.anchored = Some((point, anchoring));
        self
    }
}

/// `tile` in a box of `box_size`, drawn as at `place`; a right-click on it
/// runs `on_secondary_click`.
fn draw_tile(
    tile: GridTile,
    place: TilePlace,
    box_size: Size<Pixels>,
    on_secondary_click: Option<OnSecondaryClick>,
) -> impl IntoElement {
    let id = tile.id.clone();
    let boxed = div()
        .flex_none()
        .w(box_size.width)
        .h(box_size.height)
        .child(tile.draw(place));
    match on_secondary_click {
        Some(handler) => boxed.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, window, cx| {
            handler(&id, event.position, window, cx);
        }),
        None => boxed,
    }
}

/// `name` under `over`, as the column draws a person.
fn draw_column_entry(
    name: SharedString,
    over: impl IntoElement,
    on_secondary_click: Option<(SharedString, OnSecondaryClick)>,
) -> AnyElement {
    let label = format!("column {name}");
    div()
        .debug_selector(move || label)
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(SPACE_2)
        .w(COLUMN_WIDTH)
        .child(over)
        .child(
            TextStyle::BodySm
                .apply(div())
                .font_weight(FontWeight::SEMIBOLD)
                .max_w_full()
                .truncate()
                .child(name),
        )
        .when_some(on_secondary_click, |entry, (id, handler)| {
            entry.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, window, cx| {
                handler(&id, event.position, window, cx);
            })
        })
        .into_any_element()
}

/// The size left for the tiles in a pane of `pane`, beside the column
/// when there is one.
#[expect(clippy::arithmetic_side_effects, reason = "pixel sizes are small")]
fn tile_area(pane: Size<Pixels>, has_column: bool) -> Size<Pixels> {
    let beside = if has_column { COLUMN_WIDTH + SPACE_4 } else { px(0.0) };
    size(
        (pane.width - SPACE_4 - SPACE_4 - beside).max(px(0.0)),
        (pane.height - SPACE_4 - SPACE_4).max(px(0.0)),
    )
}

/// What the tile area of size `area` holds, top to bottom: the share, or
/// the tiles' lines.
fn draw_shown(shown: Shown, area: Size<Pixels>, handler: Option<&OnSecondaryClick>) -> Vec<AnyElement> {
    match shown {
        Shown::Stage(share) => vec![draw_tile(share, TilePlace::Stage, area, handler.cloned()).into_any_element()],
        Shown::Tiles(tiles) => {
            let layout = layout(area, tiles.len());
            let mut lines = Vec::new();
            let mut tiles = tiles.into_iter().peekable();
            while tiles.peek().is_some() {
                let line = tiles
                    .by_ref()
                    .take(layout.columns)
                    .map(|tile| draw_tile(tile, TilePlace::Grid, layout.tile, handler.cloned()));
                lines.push(
                    div()
                        .flex()
                        .flex_none()
                        .justify_center()
                        .gap(SPACE_2)
                        .children(line)
                        .into_any_element(),
                );
            }
            lines
        }
    }
}

/// The people of `column`, top to bottom.
#[expect(clippy::arithmetic_side_effects, reason = "pixel sizes are small")]
fn draw_column(
    column: Vec<ColumnEntry>,
    handler: Option<&OnSecondaryClick>,
    person_handler: Option<&OnSecondaryClick>,
) -> Vec<AnyElement> {
    let tile_size = size(COLUMN_WIDTH, COLUMN_WIDTH * 9.0 / 16.0);
    column
        .into_iter()
        .map(|entry| match entry {
            ColumnEntry::Person(person) => {
                let on_secondary_click = person_handler.cloned().map(|handler| (person.id.clone(), handler));
                let avatar = Avatar::person(person.id, person.name.clone())
                    .size(AvatarSize::Lg)
                    .speaking(person.speaking)
                    .muted(person.muted);
                draw_column_entry(person.name, avatar, on_secondary_click)
            }
            ColumnEntry::Tile(tile) => {
                let name = tile.name.clone();
                let small = draw_tile(tile, TilePlace::Column, tile_size, handler.cloned());
                draw_column_entry(name, small, None)
            }
        })
        .collect()
}

impl RenderOnce for VideoGrid {
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // The pane's place in the window, as it was drawn last: the tiles'
        // size follows it. Nothing is drawn before the first measure.
        let measured = window.use_keyed_state("video-grid pane", cx, |_, _| None::<Bounds<Pixels>>);
        let pane = *measured.read(cx);
        let handler = self.on_secondary_click;
        let has_column = !self.column.is_empty();
        let tiles = pane.map_or_else(Vec::new, |pane| {
            draw_shown(self.shown, tile_area(pane.size, has_column), handler.as_ref())
        });
        let column = draw_column(self.column, handler.as_ref(), self.on_person_secondary_click.as_ref());
        let floating = self.anchored.zip(pane).map(|((point, anchoring), pane)| {
            let anchor = div().size_0().into_any_element();
            div()
                .absolute()
                .left(point.x - pane.origin.x)
                .top(point.y - pane.origin.y)
                .child(anchoring(anchor, window, cx))
        });
        div()
            .id("video-grid")
            .relative()
            .flex()
            .size_full()
            .gap(SPACE_4)
            .p(SPACE_4)
            .on_prepaint(move |bounds, _, cx| {
                if *measured.read(cx) != Some(bounds) {
                    measured.update(cx, |held, cx| {
                        *held = Some(bounds);
                        cx.notify();
                    });
                }
            })
            .child(
                div()
                    .debug_selector(|| "video-grid tiles".to_owned())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(SPACE_2)
                    .children(tiles),
            )
            .children(has_column.then(|| {
                div()
                    .id("video-grid column")
                    .flex_none()
                    .w(COLUMN_WIDTH)
                    .h_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(SPACE_4)
                            .min_h_full()
                            .children(column),
                    )
            }))
            .children(floating)
    }
}

/// How the grid's tiles are laid out in a pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLayout {
    /// How many tiles are in a full line.
    pub columns: usize,
    /// One tile's size, 16:9.
    pub tile: Size<Pixels>,
}

/// The smallest a tile's side gets, in a pane too small for one.
const SMALLEST_SIDE: f32 = 1.0;

/// The layout of `tiles` tiles in `pane`: the number of columns that makes
/// the tiles biggest while every tile fits, `space-2` apart.
#[must_use]
#[expect(
    clippy::float_arithmetic,
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "a tile's size is a share of the pane's, and a call has few tiles"
)]
pub fn layout(pane: Size<Pixels>, tiles: usize) -> GridLayout {
    let (pane_width, pane_height, gap) = (f32::from(pane.width), f32::from(pane.height), f32::from(SPACE_2));
    let tiles = tiles.max(1);
    // How wide a tile is with `columns` in a line: as wide as its share of
    // the pane's width, or as its share of the pane's height allows.
    let width_with = |columns: usize| {
        let lines = tiles.div_ceil(columns);
        let across = (pane_width - gap * columns.saturating_sub(1) as f32) / columns as f32;
        let down = (pane_height - gap * lines.saturating_sub(1) as f32) / lines as f32;
        across.min(down * 16.0 / 9.0)
    };
    let (columns, width) =
        (1..=tiles)
            .map(|columns| (columns, width_with(columns)))
            .fold(
                (1, f32::MIN),
                |best, candidate| if candidate.1 > best.1 { candidate } else { best },
            );
    let width = width.max(SMALLEST_SIDE * 16.0 / 9.0);
    GridLayout {
        columns,
        tile: size(px(width), px(width * 9.0 / 16.0)),
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::RefCell;

    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance, point};

    use super::*;
    use crate::test_support::{bounds, draw_frame, themed_window};
    use crate::ui::popover::Popover;

    /// The tile `id` of the person of the same name.
    fn tile(id: &str) -> GridTile {
        GridTile {
            id: id.to_owned().into(),
            person: format!("@{id}:x").into(),
            name: id.to_owned().into(),
            feed: VideoFeed::new(),
            fit: Fit::Fill,
            mirrored: false,
            speaking: None,
            muted: false,
        }
    }

    /// The person `name`, who sends no picture.
    fn person(name: &str) -> ColumnEntry {
        ColumnEntry::Person(GridPerson {
            id: format!("@{name}:x").into(),
            name: name.to_owned().into(),
            speaking: None,
            muted: false,
        })
    }

    /// What a right-click reported: the tile and where.
    type Clicked = Rc<RefCell<Option<(SharedString, Point<Pixels>)>>>;

    /// A pane of a set size holding a grid.
    struct Pane {
        tiles: Vec<&'static str>,
        stage: Option<&'static str>,
        column: Vec<&'static str>,
        column_tiles: Vec<&'static str>,
        width: f32,
        height: f32,
        clicked: Clicked,
        floats: Option<Point<Pixels>>,
    }

    impl Render for Pane {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let column = self
                .column_tiles
                .iter()
                .map(|id| ColumnEntry::Tile(tile(id)))
                .chain(self.column.iter().map(|name| person(name)))
                .collect();
            let grid = match self.stage {
                Some(share) => VideoGrid::stage(tile(share), column),
                None => VideoGrid::tiles(self.tiles.iter().map(|id| tile(id)).collect(), column),
            };
            let clicked = Rc::clone(&self.clicked);
            let grid =
                grid.on_secondary_click(move |id, position, _, _| *clicked.borrow_mut() = Some((id.clone(), position)));
            let grid = match self.floats {
                Some(at) => grid.anchor(
                    at,
                    Rc::new(|anchor, _, _| {
                        Popover::new("menu", anchor)
                            .open(true)
                            .width(px(240.0))
                            .child(div().h(px(40.0)))
                            .into_any_element()
                    }),
                ),
                None => grid,
            };
            div().w(px(self.width)).h(px(self.height)).child(grid)
        }
    }

    /// Opens a `width` by `height` pane with `tiles` on video and `column`
    /// beside them.
    fn open<'cx>(
        cx: &'cx mut TestAppContext,
        tiles: &[&'static str],
        column: &[&'static str],
        (width, height): (f32, f32),
    ) -> (Clicked, &'cx mut VisualTestContext) {
        open_pane(
            cx,
            Pane {
                tiles: tiles.to_vec(),
                stage: None,
                column: column.to_vec(),
                column_tiles: Vec::new(),
                width,
                height,
                clicked: Clicked::default(),
                floats: None,
            },
        )
    }

    /// Opens `pane`.
    fn open_pane(cx: &mut TestAppContext, pane: Pane) -> (Clicked, &mut VisualTestContext) {
        let clicked = Rc::clone(&pane.clicked);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| pane);
        cx.run_until_parked();
        (clicked, cx)
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_tiles_are_one_size_in_the_middle_of_the_pane(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, &["juno", "myra"], &[], (1000.0, 400.0));

        let (juno, myra) = (bounds(cx, "video tile juno"), bounds(cx, "video tile myra"));

        assert_eq!(juno.size, size(px(480.0), px(270.0)));
        assert_eq!(myra.size, juno.size);
        assert_eq!(myra.left() - juno.right(), SPACE_2);
        assert_eq!((juno.left(), juno.top()), (px(16.0), px(65.0)));
    }

    #[gpui::test]
    fn a_last_line_that_is_not_full_is_centred(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, &["juno", "myra", "odo"], &[], (1000.0, 700.0));

        let (juno, odo) = (bounds(cx, "video tile juno"), bounds(cx, "video tile odo"));

        assert_eq!(odo.size, juno.size);
        assert!(odo.top() > juno.bottom(), "{odo:?} {juno:?}");
        assert_eq!(odo.center().x, px(500.0));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn people_without_video_are_in_a_column_at_the_right(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, &["juno"], &["myra", "odo"], (1000.0, 400.0));

        let (juno, myra, odo) = (
            bounds(cx, "video tile juno"),
            bounds(cx, "column myra"),
            bounds(cx, "column odo"),
        );

        assert_eq!(myra.left(), px(896.0));
        assert_eq!(myra.size.width, px(88.0));
        assert_eq!(odo.top() - myra.bottom(), SPACE_4);
        // The tiles keep to what the column leaves: 864 by 368.
        assert_eq!(juno.size.height, px(368.0));
        assert!((juno.size.width - px(654.2)).abs() < px(1.0), "{juno:?}");
        assert!(juno.right() <= myra.left() - SPACE_4, "{juno:?} {myra:?}");
    }

    #[gpui::test]
    fn a_screen_share_takes_the_whole_tile_area(cx: &mut TestAppContext) {
        let (_, cx) = open_pane(
            cx,
            Pane {
                tiles: Vec::new(),
                stage: Some("screen"),
                column: vec!["odo"],
                column_tiles: vec!["juno"],
                width: 1000.0,
                height: 400.0,
                clicked: Clicked::default(),
                floats: None,
            },
        );

        let (share, juno, odo) = (
            bounds(cx, "video tile screen"),
            bounds(cx, "video tile juno"),
            bounds(cx, "column odo"),
        );

        assert_eq!(share.size, size(px(864.0), px(368.0)));
        assert_eq!(juno.size, size(px(88.0), px(49.5)));
        assert!(juno.top() < odo.top(), "{juno:?} {odo:?}");
        assert!(cx.debug_bounds("video tile screen screen").is_some());
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn a_right_click_reports_the_tile_and_where(cx: &mut TestAppContext) {
        let (clicked, cx) = open(cx, &["juno", "myra"], &[], (1000.0, 400.0));
        let myra = bounds(cx, "video tile myra");
        let at = point(myra.left() + px(30.0), myra.top() + px(40.0));

        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());

        assert_eq!(*clicked.borrow(), Some(("myra".into(), at)));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn what_floats_at_a_point_opens_just_under_it(cx: &mut TestAppContext) {
        let at = point(px(300.0), px(120.0));
        let (_, cx) = open_pane(
            cx,
            Pane {
                tiles: vec!["juno"],
                stage: None,
                column: Vec::new(),
                column_tiles: Vec::new(),
                width: 1000.0,
                height: 400.0,
                clicked: Clicked::default(),
                floats: Some(at),
            },
        );
        // It is placed once its anchor is measured, and arrives at once.
        cx.update(|_, cx| cx.set_reduce_motion(true));
        draw_frame(cx);
        draw_frame(cx);

        let popover = bounds(cx, "popover menu");

        assert_eq!(popover.origin, point(at.x, at.y + SPACE_2));
    }

    #[gpui::test]
    fn a_left_click_does_nothing(cx: &mut TestAppContext) {
        let (clicked, cx) = open(cx, &["juno"], &[], (1000.0, 400.0));
        let juno = bounds(cx, "video tile juno");

        cx.simulate_click(juno.center(), Modifiers::none());

        assert_eq!(*clicked.borrow(), None);
    }

    /// Checks that `tiles` tiles in a pane of `width` by `height` are laid
    /// out in `columns` columns, each `tenths` tenths of a pixel wide and
    /// tall.
    #[expect(
        clippy::float_arithmetic,
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "sizes are compared to a tenth of a pixel"
    )]
    fn assert_layout((width, height): (f32, f32), tiles: usize, columns: usize, wide: i32, tall: i32) {
        let layout = layout(size(px(width), px(height)), tiles);
        let tenths = |length: Pixels| (f32::from(length) * 10.0).round() as i32;
        assert_eq!(
            (layout.columns, tenths(layout.tile.width), tenths(layout.tile.height)),
            (columns, wide, tall),
            "{tiles} in {width} by {height}"
        );
    }

    #[test]
    fn one_tile_is_as_big_as_the_pane_lets_it() {
        assert_layout((1600.0, 400.0), 1, 1, 7111, 4000);
        assert_layout((400.0, 900.0), 1, 1, 4000, 2250);
    }

    #[test]
    fn two_tiles_sit_side_by_side_in_a_wide_pane_and_stacked_in_a_tall_one() {
        assert_layout((1600.0, 400.0), 2, 2, 7111, 4000);
        assert_layout((400.0, 900.0), 2, 1, 4000, 2250);
    }

    #[test]
    fn the_columns_are_the_number_that_makes_the_tiles_biggest() {
        // Three stacked are bigger than two lines of two.
        assert_layout((800.0, 800.0), 3, 1, 4646, 2613);
        assert_layout((800.0, 800.0), 4, 2, 3960, 2228);
        assert_layout((1600.0, 600.0), 5, 3, 5262, 2960);
        // Five lines of two are bigger than three of three.
        assert_layout((900.0, 900.0), 9, 2, 3086, 1736);
    }

    #[test]
    fn a_pane_smaller_than_a_tile_still_gets_a_size() {
        for tiles in [1, 3, 9] {
            let layout = layout(size(px(10.0), px(4.0)), tiles);
            assert!(
                layout.tile.width > px(0.0) && layout.tile.height > px(0.0),
                "{layout:?}"
            );
        }
        let empty = layout(size(px(0.0), px(0.0)), 2);
        assert!(empty.tile.width > px(0.0) && empty.tile.height > px(0.0), "{empty:?}");
    }
}
