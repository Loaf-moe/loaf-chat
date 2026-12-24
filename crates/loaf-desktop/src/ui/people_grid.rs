//! The design system's People grid: the people in a voice channel's call,
//! each an avatar over their name, side by side in the middle of the pane.

use alloc::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, RenderOnce,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;

use crate::messages;
use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::popover::Anchoring;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_2, SPACE_8};

/// How wide a person is: their name ends in an ellipsis past it.
const PERSON_WIDTH: Pixels = px(88.0);

/// Someone the grid shows: their avatar over their name.
#[derive(IntoElement)]
pub struct GridPerson {
    /// Their user id, which picks their avatar's colours.
    pub id: SharedString,
    /// Their name, as they wrote it.
    pub name: SharedString,
    /// How loud they are, 0 to 100, while they speak.
    pub speaking: Option<u8>,
    /// Whether their microphone is off.
    pub muted: bool,
}

/// What a right-click on a person runs, with their id.
type OnSecondaryClick = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// The people in a call, or the line that says nobody is in it.
#[derive(IntoElement)]
pub struct PeopleGrid {
    /// The people, in the order they joined.
    people: Vec<GridPerson>,
    /// What it says with nobody to show.
    nobody: SharedString,
    /// What a right-click on a person runs.
    on_secondary_click: Option<OnSecondaryClick>,
    /// The person something floats by, and what anchors it to them.
    anchored: Option<(SharedString, Anchoring)>,
}

impl PeopleGrid {
    /// `people` in order; `nobody` is what it says with none.
    pub fn new(people: Vec<GridPerson>, nobody: impl Into<SharedString>) -> Self {
        Self {
            people,
            nobody: nobody.into(),
            on_secondary_click: None,
            anchored: None,
        }
    }

    /// Runs `handler` with the id of a person who is right-clicked.
    #[must_use]
    pub fn on_secondary_click(mut self, handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static) -> Self {
        self.on_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Makes the person `id` the anchor of what `anchoring` floats by
    /// them.
    #[must_use]
    pub fn anchor(mut self, id: SharedString, anchoring: Anchoring) -> Self {
        self.anchored = Some((id, anchoring));
        self
    }
}

/// `person` as the grid draws them: their avatar over their name. A
/// right-click on them runs `on_secondary_click`.
fn draw_person(person: GridPerson, on_secondary_click: Option<OnSecondaryClick>) -> impl IntoElement {
    let label = format!("person {}", person.name);
    let avatar = Avatar::person(person.id.clone(), person.name.clone())
        .size(AvatarSize::Xl)
        .speaking(person.speaking)
        .muted(person.muted);
    div()
        .debug_selector(move || label)
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(SPACE_2)
        .w(PERSON_WIDTH)
        .child(avatar)
        .child(
            div()
                .max_w_full()
                .truncate()
                .child(Text::new(TextStyle::TitleSm, person.name)),
        )
        .when_some(on_secondary_click, |tile, handler| {
            tile.on_mouse_down(MouseButton::Right, move |_, window, cx| {
                handler(&person.id, window, cx);
            })
        })
}

impl RenderOnce for PeopleGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // The lines sit in the middle of a wrapper at least as tall as the
        // pane, so a grid taller than the pane starts at its top and
        // scrolls.
        let grid = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .content_center()
            .items_center()
            .gap(SPACE_8)
            .p(SPACE_8)
            .w_full()
            .min_h_full();
        let grid = if self.people.is_empty() {
            grid.child(Text::new(TextStyle::Body, messages::NOBODY_IN_CALL).tone(Tone::Muted))
        } else {
            let (on_secondary_click, anchored) = (self.on_secondary_click, self.anchored);
            let people: Vec<AnyElement> = self
                .people
                .into_iter()
                .map(|person| {
                    let anchoring = anchored
                        .as_ref()
                        .filter(|(id, _)| *id == person.id)
                        .map(|(_, anchoring)| Rc::clone(anchoring));
                    let tile = draw_person(person, on_secondary_click.clone()).into_any_element();
                    match anchoring {
                        Some(anchoring) => anchoring(tile, window, cx),
                        None => tile,
                    }
                })
                .collect();
            grid.children(people)
        };
        div().id("people-grid").size_full().overflow_y_scrollbar().child(grid)
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::RefCell;

    use gpui::{Bounds, Context, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::{bounds, themed_window};
    use crate::ui::theme::SPACE_8;

    /// A pane of a set size holding a grid of a number of people.
    struct Pane {
        people: u32,
        width: Pixels,
        height: Pixels,
    }

    impl Render for Pane {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let people = (0..self.people)
                .map(|number| GridPerson {
                    id: format!("@p{number}:x").into(),
                    name: format!("p{number}").into(),
                    speaking: None,
                    muted: false,
                })
                .collect();
            div()
                .debug_selector(|| "pane".to_owned())
                .w(self.width)
                .h(self.height)
                .child(PeopleGrid::new(people))
        }
    }

    /// Opens a `width` by `height` pane with `people` people in its grid.
    fn open(cx: &mut TestAppContext, people: u32, width: f32, height: f32) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Pane {
            people,
            width: px(width),
            height: px(height),
        });
        cx.run_until_parked();
        cx
    }

    #[gpui::test]
    fn everyone_is_drawn_in_order(cx: &mut TestAppContext) {
        let cx = open(cx, 4, 800.0, 600.0);
        let people: Vec<Bounds<Pixels>> = (0_u32..4)
            .map(|number| bounds(cx, &format!("person p{number}")))
            .collect();
        assert!(
            people.is_sorted_by(|left, right| left.right() < right.left()),
            "{people:?}"
        );
        assert!(
            people.iter().all(|person| person.top() == people[0].top()),
            "{people:?}"
        );
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions in a small window")]
    fn people_sit_in_the_middle_of_the_pane(cx: &mut TestAppContext) {
        let cx = open(cx, 2, 800.0, 600.0);
        let pane = bounds(cx, "pane");
        let first = bounds(cx, "person p0");
        let second = bounds(cx, "person p1");
        assert_eq!(second.left() - first.right(), SPACE_8);
        assert_eq!(first.left() - pane.left(), pane.right() - second.right());
        assert_eq!(first.top() - pane.top(), pane.bottom() - first.bottom());
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions in a small window")]
    fn people_wrap_to_a_new_line(cx: &mut TestAppContext) {
        let cx = open(cx, 4, 400.0, 600.0);
        let first = bounds(cx, "person p0");
        let last = bounds(cx, "person p3");
        assert_eq!(last.top() - first.bottom(), SPACE_8);
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions in a small window")]
    fn a_grid_taller_than_the_pane_starts_at_its_top(cx: &mut TestAppContext) {
        let cx = open(cx, 40, 400.0, 300.0);
        let pane = bounds(cx, "pane");
        let first = bounds(cx, "person p0");
        assert_eq!(first.top() - pane.top(), SPACE_8);
    }

    #[gpui::test]
    fn a_long_name_stays_as_wide_as_the_rest(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| LongName);
        cx.run_until_parked();
        let long = bounds(cx, &format!("person {}", "a".repeat(80)));
        let short = bounds(cx, "person b");
        assert_eq!(long.size.width, short.size.width);
    }

    /// A grid of someone speaking, someone muted and someone quiet, which
    /// keeps who was right-clicked and anchors a marker to the last.
    struct Voices {
        /// The ids right-clicked.
        clicked: Rc<RefCell<Vec<SharedString>>>,
    }

    impl Render for Voices {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let person = |name: &'static str, speaking, muted| GridPerson {
                id: format!("@{name}:x").into(),
                name: name.into(),
                speaking,
                muted,
            };
            let clicked = Rc::clone(&self.clicked);
            let anchoring: Anchoring = Rc::new(|tile, _, _| {
                div()
                    .debug_selector(|| "anchor".to_owned())
                    .child(tile)
                    .into_any_element()
            });
            div().w(px(800.0)).h(px(400.0)).child(
                PeopleGrid::new(
                    vec![
                        person("myra", Some(50), false),
                        person("juno", None, true),
                        person("odo", None, false),
                    ],
                    "nobody here",
                )
                .on_secondary_click(move |id, _, _| clicked.borrow_mut().push(id.clone()))
                .anchor("@odo:x".into(), anchoring),
            )
        }
    }

    /// Opens the grid of voices, and returns who gets right-clicked.
    fn open_voices(cx: &mut TestAppContext) -> (Rc<RefCell<Vec<SharedString>>>, &mut VisualTestContext) {
        let clicked = Rc::<RefCell<Vec<SharedString>>>::default();
        let voices = Voices {
            clicked: Rc::clone(&clicked),
        };
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| voices);
        cx.run_until_parked();
        (clicked, cx)
    }

    #[gpui::test]
    fn a_speaking_person_is_ringed_and_a_muted_person_has_the_badge(cx: &mut TestAppContext) {
        let (_, cx) = open_voices(cx);

        assert!(cx.debug_bounds("avatar @myra:x ring").is_some());
        assert!(cx.debug_bounds("avatar @myra:x muted").is_none());
        assert!(cx.debug_bounds("avatar @juno:x muted").is_some());
        assert!(cx.debug_bounds("avatar @juno:x ring").is_none());
        assert!(cx.debug_bounds("avatar @odo:x ring").is_none());
    }

    #[gpui::test]
    fn a_right_click_reports_the_person_and_a_left_click_reports_nothing(cx: &mut TestAppContext) {
        let (clicked, cx) = open_voices(cx);
        let juno = bounds(cx, "person juno").center();

        cx.simulate_click(juno, Modifiers::none());
        assert_eq!(*clicked.borrow(), Vec::<SharedString>::new());
        cx.simulate_mouse_down(juno, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(juno, MouseButton::Right, Modifiers::none());
        assert_eq!(*clicked.borrow(), ["@juno:x"]);
    }

    #[gpui::test]
    fn the_anchored_person_is_wrapped_where_they_stand(cx: &mut TestAppContext) {
        let (_, cx) = open_voices(cx);

        assert_eq!(bounds(cx, "anchor"), bounds(cx, "person odo"));
        assert!(bounds(cx, "person juno").right() < bounds(cx, "anchor").left());
    }

    /// A grid of someone with a long name and someone with a short one.
    struct LongName;

    impl Render for LongName {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let people = vec![
                GridPerson {
                    id: "@a:x".into(),
                    name: "a".repeat(80).into(),
                    speaking: None,
                    muted: false,
                },
                GridPerson {
                    id: "@b:x".into(),
                    name: "b".into(),
                    speaking: None,
                    muted: false,
                },
            ];
            div().w(px(800.0)).h(px(600.0)).child(PeopleGrid::new(people))
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions in a small window")]
    fn nobody_says_so(cx: &mut TestAppContext) {
        let cx = open(cx, 0, 800.0, 600.0);
        let pane = bounds(cx, "pane");
        let line = bounds(cx, &format!("text {}", messages::NOBODY_IN_CALL));
        assert_eq!(line.left() - pane.left(), pane.right() - line.right());
        assert_eq!(line.top() - pane.top(), pane.bottom() - line.bottom());
    }
}
