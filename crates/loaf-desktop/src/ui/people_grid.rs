//! The design system's People grid: the people in a voice channel's call,
//! each an avatar over their name, side by side in the middle of the pane.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _,
    Window, div, px,
};
use gpui_component::scroll::ScrollableElement as _;

use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_2, SPACE_8};

/// How wide a person is: their name ends in an ellipsis past it.
const PERSON_WIDTH: Pixels = px(88.0);

/// Someone the grid shows.
pub struct GridPerson {
    /// Their user id, which picks their avatar's colours.
    pub id: SharedString,
    /// Their name, as they wrote it.
    pub name: SharedString,
}

/// The people in a call, or the line that says nobody is in it.
#[derive(IntoElement)]
pub struct PeopleGrid {
    /// The people, in the order they joined.
    people: Vec<GridPerson>,
    /// What it says with nobody to show.
    nobody: SharedString,
}

impl PeopleGrid {
    /// `people` in order; `nobody` is what it says with none.
    pub fn new(people: Vec<GridPerson>, nobody: impl Into<SharedString>) -> Self {
        Self {
            people,
            nobody: nobody.into(),
        }
    }
}

/// `person` as the grid draws them: their avatar over their name.
fn draw_person(person: GridPerson) -> impl IntoElement {
    let label = format!("person {}", person.name);
    div()
        .debug_selector(move || label)
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(SPACE_2)
        .w(PERSON_WIDTH)
        .child(Avatar::person(person.id, person.name.clone()).size(AvatarSize::Xl))
        .child(
            div()
                .max_w_full()
                .truncate()
                .child(Text::new(TextStyle::TitleSm, person.name)),
        )
}

impl RenderOnce for PeopleGrid {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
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
            grid.child(Text::new(TextStyle::Body, self.nobody).tone(Tone::Muted))
        } else {
            grid.children(self.people.into_iter().map(draw_person))
        };
        div().id("people-grid").size_full().overflow_y_scrollbar().child(grid)
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Bounds, Context, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::themed_window;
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
                })
                .collect();
            div()
                .debug_selector(|| "pane".to_owned())
                .w(self.width)
                .h(self.height)
                .child(PeopleGrid::new(people, "nobody here"))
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

    /// Where `selector` draws.
    fn bounds(cx: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
        let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} isn't drawn"))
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

    /// A grid of someone with a long name and someone with a short one.
    struct LongName;

    impl Render for LongName {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let people = vec![
                GridPerson {
                    id: "@a:x".into(),
                    name: "a".repeat(80).into(),
                },
                GridPerson {
                    id: "@b:x".into(),
                    name: "b".into(),
                },
            ];
            div()
                .w(px(800.0))
                .h(px(600.0))
                .child(PeopleGrid::new(people, "nobody here"))
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions in a small window")]
    fn nobody_says_so(cx: &mut TestAppContext) {
        let cx = open(cx, 0, 800.0, 600.0);
        let pane = bounds(cx, "pane");
        let line = bounds(cx, "text nobody here");
        assert_eq!(line.left() - pane.left(), pane.right() - line.right());
        assert_eq!(line.top() - pane.top(), pane.bottom() - line.bottom());
    }
}
