//! The design system's video tile: one picture in the Video grid, with
//! its name and the marks of who sends it.

use alloc::rc::Rc;

use crate::ui::icon::IconName;
use gpui::{
    App, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, RenderOnce, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, Sizable as _};

use crate::ui::avatar::{Avatar, AvatarSize, HALO_OPACITY, halo_reach};
use crate::ui::fonts;
use crate::ui::theme::{RADIUS_FULL, RADIUS_LG, RADIUS_MD, SPACE_1, SPACE_2, Scheme, cream_100, forest_900};
use crate::ui::video::{Fit, Video, VideoFeed};

/// How see-through the name's pill is.
const PILL_OPACITY: f32 = 0.66;

/// How see-through the avatar is before the first frame.
const WAITING_OPACITY: f32 = 0.6;

/// The side of the marks in the name's pill.
const MARK: Pixels = px(12.0);

/// Where a tile is, which sets its corners, its speaking ring and whether
/// its name is on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TilePlace {
    /// Among the grid's tiles.
    #[default]
    Grid,
    /// In the column beside a screen share, 88px wide; the name is drawn
    /// under it by the grid.
    Column,
    /// A screen share, alone in the tile area.
    Stage,
}

impl TilePlace {
    /// The tile's corner.
    const fn radius(self) -> Pixels {
        match self {
            Self::Grid | Self::Stage => RADIUS_LG,
            Self::Column => RADIUS_MD,
        }
    }

    /// The speaking ring of a tile here.
    const fn ring(self) -> Ring {
        match self {
            Self::Grid | Self::Stage => Ring { width: 3.0, halo: 6.0 },
            Self::Column => Ring { width: 2.0, halo: 3.0 },
        }
    }
}

/// A tile's speaking ring.
struct Ring {
    /// How wide it is.
    width: f32,
    /// How far its halo reaches past it at the loudest.
    halo: f32,
}

/// What a right-click on a tile runs, with where the pointer is in the
/// window.
type OnSecondaryClick = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// One picture, filling the box it is put in: the box sets its size.
#[derive(IntoElement)]
pub struct VideoTile {
    /// Names the tile.
    id: SharedString,
    /// The user id of who sends it, which picks their avatar's colours.
    person: SharedString,
    /// What its pill reads: the person's name, or whose screen it is.
    name: SharedString,
    /// The picture's frames.
    feed: VideoFeed,
    /// How the picture sits in the tile.
    fit: Fit,
    /// Whether the picture is flipped left to right.
    mirrored: bool,
    /// How loud the person is, 0 to 100, while they speak.
    speaking: Option<u8>,
    /// Whether the person's microphone is off.
    muted: bool,
    /// Where the tile is.
    place: TilePlace,
    /// What a right-click on the tile runs.
    on_secondary_click: Option<OnSecondaryClick>,
}

impl VideoTile {
    /// The tile `id` of the picture in `feed` that the person whose user
    /// id is `person` sends, reading `name`, filled by the picture.
    pub fn new(
        id: impl Into<SharedString>,
        person: impl Into<SharedString>,
        name: impl Into<SharedString>,
        feed: VideoFeed,
    ) -> Self {
        Self {
            id: id.into(),
            person: person.into(),
            name: name.into(),
            feed,
            fit: Fit::Fill,
            mirrored: false,
            speaking: None,
            muted: false,
            place: TilePlace::Grid,
            on_secondary_click: None,
        }
    }

    /// What the tile reads.
    #[must_use]
    pub const fn name(&self) -> &SharedString {
        &self.name
    }

    /// Runs `handler` with where the pointer is in the window when the
    /// tile is right-clicked.
    #[must_use]
    pub fn on_secondary_click(mut self, handler: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_secondary_click = Some(Rc::new(handler));
        self
    }

    /// How the picture sits in the tile.
    #[must_use]
    pub const fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// Flips the picture left to right: the person's own camera, on their
    /// own screen.
    #[must_use]
    pub const fn mirrored(mut self, mirrored: bool) -> Self {
        self.mirrored = mirrored;
        self
    }

    /// Draws the speaking ring at `level`, 0 to 100; a muted person never
    /// shows it.
    #[must_use]
    pub const fn speaking(mut self, level: Option<u8>) -> Self {
        self.speaking = level;
        self
    }

    /// Marks the person's microphone as off.
    #[must_use]
    pub const fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Where the tile is.
    #[must_use]
    pub const fn place(mut self, place: TilePlace) -> Self {
        self.place = place;
        self
    }

    /// The pill at the tile's bottom left: a mark, when there is one, and
    /// the name on one line.
    fn draw_pill(&self) -> impl IntoElement + use<> {
        let mark = match self.place {
            TilePlace::Stage => Some((IconName::Monitor, "screen")),
            TilePlace::Grid | TilePlace::Column => self.muted.then_some((IconName::MicOff, "muted")),
        };
        let name = format!("video tile {} name", self.id);
        div()
            .debug_selector(move || name)
            .absolute()
            .left(SPACE_2)
            .bottom(SPACE_2)
            .max_w(gpui::relative(0.9))
            .flex()
            .items_center()
            .gap(SPACE_1)
            .px(SPACE_2)
            .py(px(2.0))
            .rounded(RADIUS_FULL)
            .bg(forest_900().opacity(PILL_OPACITY))
            .text_color(cream_100())
            .font_family(fonts::BODY)
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(12.0))
            .line_height(px(16.0))
            .children(mark.map(|(icon, mark_name)| {
                let selector = format!("video tile {} {mark_name}", self.id);
                div()
                    .debug_selector(move || selector)
                    .flex_none()
                    .child(Icon::new(icon).with_size(MARK).text_color(cream_100()))
            }))
            .child(div().min_w_0().truncate().child(self.name.clone()))
    }
}

impl RenderOnce for VideoTile {
    #[expect(
        clippy::float_arithmetic,
        clippy::arithmetic_side_effects,
        reason = "the ring and the halo reach past the tile by float widths"
    )]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let radius = self.place.radius();
        let Ring {
            width: ring,
            halo: farthest,
        } = self.place.ring();
        let speaking = self.speaking.filter(|_| !self.muted && self.place != TilePlace::Stage);
        let halo = speaking.map(|level| {
            let key = ElementId::from(SharedString::from(format!("video tile halo {}", self.id)));
            halo_reach(key, farthest, level, window, cx)
        });
        let id = self.id.clone();
        let around = |reach: f32, name: &'static str, fill: Hsla| {
            let selector = format!("video tile {id} {name}");
            div()
                .debug_selector(move || selector)
                .absolute()
                .top(px(-reach))
                .left(px(-reach))
                .right(px(-reach))
                .bottom(px(-reach))
                .rounded(radius + px(reach))
                .bg(fill)
        };
        let ground = match self.place {
            TilePlace::Stage => forest_900(),
            TilePlace::Grid | TilePlace::Column => scheme.surface_sunken,
        };
        let waiting = self.feed.latest().is_none().then(|| {
            let selector = format!("video tile {} avatar", self.id);
            div()
                .debug_selector(move || selector)
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(WAITING_OPACITY)
                .child(Avatar::person(self.person.clone(), self.name.clone()).size(AvatarSize::Lg))
        });
        let pill = (self.place != TilePlace::Column).then(|| self.draw_pill());
        let selector = format!("video tile {}", self.id);
        let picture = Video::new(self.feed)
            .fit(self.fit)
            .mirrored(self.mirrored)
            .rounded(radius);
        div()
            .debug_selector(move || selector)
            .relative()
            .size_full()
            .when_some(self.on_secondary_click, |tile, handler| {
                tile.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, window, cx| {
                    handler(event.position, window, cx);
                })
            })
            .when_some(halo.filter(|reach| *reach > 0.0), |tile, reach| {
                tile.child(around(ring + reach, "halo", scheme.success.opacity(HALO_OPACITY)))
            })
            .when(speaking.is_some(), |tile| {
                tile.child(around(ring, "ring", scheme.success))
            })
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(radius)
                    .overflow_hidden()
                    .bg(ground)
                    .child(picture)
                    .children(waiting)
                    .children(pill),
            )
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::{bounds, grey_frame, themed_window};

    /// Juno's tile, 320 by 180, 20px into the window.
    struct Screen {
        feed: VideoFeed,
        speaking: Option<u8>,
        muted: bool,
        place: TilePlace,
    }

    impl Render for Screen {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().p(px(20.0)).child(
                div().w(px(320.0)).h(px(180.0)).child(
                    VideoTile::new("juno", "@juno:x", "Juno", self.feed.clone())
                        .speaking(self.speaking)
                        .muted(self.muted)
                        .place(self.place),
                ),
            )
        }
    }

    /// Opens Juno's tile as `screen` has it.
    fn open(cx: &mut TestAppContext, screen: Screen) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| screen);
        cx.run_until_parked();
        cx
    }

    /// Juno's tile in the grid, silent, with no frame yet.
    fn silent() -> Screen {
        Screen {
            feed: VideoFeed::new(),
            speaking: None,
            muted: false,
            place: TilePlace::Grid,
        }
    }

    #[gpui::test]
    fn the_avatar_waits_for_the_first_frame(cx: &mut TestAppContext) {
        let screen = silent();
        let feed = screen.feed.clone();
        let cx = open(cx, screen);
        assert!(cx.debug_bounds("video tile juno avatar").is_some());
        assert!(cx.debug_bounds("video tile juno name").is_some());

        feed.show(grey_frame());
        cx.run_until_parked();

        assert_eq!(cx.debug_bounds("video tile juno avatar"), None);
        assert_eq!(bounds(cx, "video frame"), bounds(cx, "video tile juno"));
    }

    #[gpui::test]
    fn someone_speaking_has_a_ring_around_the_tile(cx: &mut TestAppContext) {
        let cx = open(
            cx,
            Screen {
                speaking: Some(0),
                ..silent()
            },
        );

        let (tile, ring) = (bounds(cx, "video tile juno"), bounds(cx, "video tile juno ring"));

        assert!(ring.left() < tile.left() && ring.top() < tile.top());
        assert!(ring.right() > tile.right() && ring.bottom() > tile.bottom());
    }

    #[gpui::test]
    fn a_tile_in_the_column_has_a_ring_and_no_name(cx: &mut TestAppContext) {
        let cx = open(
            cx,
            Screen {
                speaking: Some(0),
                place: TilePlace::Column,
                ..silent()
            },
        );

        let (tile, ring) = (bounds(cx, "video tile juno"), bounds(cx, "video tile juno ring"));

        assert!(ring.left() < tile.left());
        assert_eq!(cx.debug_bounds("video tile juno name"), None);
    }

    #[gpui::test]
    fn a_muted_person_shows_the_mark_and_never_the_ring(cx: &mut TestAppContext) {
        let cx = open(
            cx,
            Screen {
                speaking: Some(80),
                muted: true,
                ..silent()
            },
        );

        assert!(cx.debug_bounds("video tile juno muted").is_some());
        assert_eq!(cx.debug_bounds("video tile juno ring"), None);
    }

    #[gpui::test]
    fn a_screen_share_shows_the_monitor_and_no_ring(cx: &mut TestAppContext) {
        let cx = open(
            cx,
            Screen {
                speaking: Some(80),
                place: TilePlace::Stage,
                ..silent()
            },
        );

        assert!(cx.debug_bounds("video tile juno screen").is_some());
        assert_eq!(cx.debug_bounds("video tile juno ring"), None);
        assert_eq!(cx.debug_bounds("video tile juno muted"), None);
    }
}
