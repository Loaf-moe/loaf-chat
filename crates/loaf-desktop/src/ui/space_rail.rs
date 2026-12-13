//! The design system's Space rail: the column of spaces down the window's
//! leading edge. Home first, a short divider, then one tile per space.

use alloc::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_kit_assets::IconName;

use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::focus_ring::focus_ring;
use crate::ui::icon_button::IconButton;
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_FULL, SPACE_1, SPACE_2, SPACE_4, SPACE_6, Scheme};

/// How wide the rail is.
const WIDTH: Pixels = px(64.0);
/// The current marker's width.
const MARKER_WIDTH: Pixels = px(4.0);
/// The current marker's height.
const MARKER_HEIGHT: Pixels = px(20.0);
/// The name Home goes by in tests.
const HOME: &str = "Home";
/// Home's tooltip.
const HOME_LABEL: &str = "home";

/// What a pick runs: the space's id, or `None` for Home.
type OnPick = Rc<dyn Fn(Option<&SharedString>, &mut Window, &mut App)>;

/// A space on the rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RailItem {
    /// The space's id: what a pick reports, and what picks its colours.
    pub id: SharedString,
    /// Its name: its initials and its tooltip.
    pub name: SharedString,
}

/// Home, then one tile per space, with a marker beside the current one.
#[derive(IntoElement)]
pub struct SpaceRail {
    /// The spaces, top to bottom.
    spaces: Vec<RailItem>,
    /// The current space's id; `None` is Home.
    current: Option<SharedString>,
    /// What a pick runs.
    on_pick: Option<OnPick>,
}

impl SpaceRail {
    /// The rail over `spaces`, with Home current.
    #[must_use]
    pub const fn new(spaces: Vec<RailItem>) -> Self {
        Self {
            spaces,
            current: None,
            on_pick: None,
        }
    }

    /// Marks the space `current` as current; `None` is Home.
    #[must_use]
    pub fn current(mut self, current: Option<SharedString>) -> Self {
        self.current = current;
        self
    }

    /// Runs `handler` when Home or a space is picked.
    #[must_use]
    pub fn on_pick(mut self, handler: impl Fn(Option<&SharedString>, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }
}

/// One item on the rail, full width, with the marker on the rail's leading
/// edge when it is current.
fn item(name: &SharedString, current: bool, scheme: &Scheme, content: impl IntoElement) -> impl IntoElement {
    let item_name = format!("rail-item {name}");
    let current_name = format!("rail-item {name} current");
    div()
        .debug_selector(move || item_name)
        .relative()
        .flex()
        .flex_none()
        .justify_center()
        .w_full()
        .when(current, |item| {
            item.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .debug_selector(move || current_name)
                            .w(MARKER_WIDTH)
                            .h(MARKER_HEIGHT)
                            .rounded_r(RADIUS_FULL)
                            .bg(scheme.ink),
                    ),
            )
        })
        .child(content)
}

/// The tile for `space`: its avatar, labelled by a tooltip; a press picks it.
fn tile(space: &RailItem, on_pick: Option<OnPick>, scheme: &Scheme) -> AnyElement {
    let tip = space.name.clone();
    let id = space.id.clone();
    let ring = focus_ring(scheme);
    div()
        .id(SharedString::from(format!("rail-space {}", space.id)))
        .flex_none()
        .rounded(AvatarSize::Md.room_radius())
        .tab_stop(true)
        .focus_visible(move |style| style.shadow(ring))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .when_some(on_pick, |tile, on_pick| {
            tile.cursor_pointer()
                .on_click(move |_, window, cx| on_pick(Some(&id), window, cx))
        })
        .child(Avatar::room(space.id.clone(), space.name.clone()))
        .into_any_element()
}

impl RenderOnce for SpaceRail {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let home_current = self.current.is_none();
        let home_pick = self.on_pick.clone();
        let home = IconButton::new("rail-home", IconName::House, HOME_LABEL)
            .active(home_current)
            .when_some(home_pick, |button, on_pick| {
                button.on_click(move |_, window, cx| on_pick(None, window, cx))
            });
        let spaces: Vec<AnyElement> = self
            .spaces
            .iter()
            .map(|space| {
                let current = self.current.as_ref() == Some(&space.id);
                item(
                    &space.name,
                    current,
                    &scheme,
                    tile(space, self.on_pick.clone(), &scheme),
                )
                .into_any_element()
            })
            .collect();

        div()
            .debug_selector(|| "space-rail".to_owned())
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(SPACE_2)
            .w(WIDTH)
            .h_full()
            .pt(SPACE_1)
            .pb(SPACE_4)
            .bg(scheme.bg)
            .child(item(&HOME.into(), home_current, &scheme, home))
            .child(
                div()
                    .flex_none()
                    .w(SPACE_6)
                    .h(LINE_HAIRLINE)
                    .my(SPACE_1)
                    .bg(scheme.border),
            )
            .children(spaces)
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::RefCell;

    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::themed_window;

    /// What the rail last reported: `Some(None)` is Home.
    type Picked = Rc<RefCell<Option<Option<String>>>>;

    /// A rail with two spaces; picks are recorded.
    struct Rail {
        current: Option<SharedString>,
        picked: Picked,
    }

    impl Render for Rail {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let picked = Rc::clone(&self.picked);
            div().h(px(400.0)).child(
                SpaceRail::new(vec![
                    RailItem {
                        id: "!loaf:x".into(),
                        name: "Loaf".into(),
                    },
                    RailItem {
                        id: "!crumbs:x".into(),
                        name: "Crumbs".into(),
                    },
                ])
                .current(self.current.clone())
                .on_pick(move |id, _, _| {
                    *picked.borrow_mut() = Some(id.map(ToString::to_string));
                }),
            )
        }
    }

    /// Opens the rail with `current` current, in light.
    fn open<'cx>(cx: &'cx mut TestAppContext, current: Option<&str>, picked: Picked) -> &'cx mut VisualTestContext {
        let current = current.map(|id| SharedString::from(id.to_owned()));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Rail { current, picked });
        cx.run_until_parked();
        cx
    }

    /// Clicks the middle of what carries `selector`.
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn home_is_current_with_no_space_picked(cx: &mut TestAppContext) {
        let cx = open(cx, None, Rc::default());
        assert!(cx.debug_bounds("rail-item Home current").is_some());
        assert!(cx.debug_bounds("rail-item Loaf current").is_none());
        assert!(cx.debug_bounds("icon-button home").is_some());
    }

    #[gpui::test]
    fn a_picked_space_is_current_and_home_is_not(cx: &mut TestAppContext) {
        let cx = open(cx, Some("!loaf:x"), Rc::default());
        assert!(cx.debug_bounds("rail-item Loaf current").is_some());
        assert!(cx.debug_bounds("rail-item Home current").is_none());
        let rail = cx.debug_bounds("space-rail").unwrap();
        let marker = cx.debug_bounds("rail-item Loaf current").unwrap();
        assert_eq!(marker.left(), rail.left());
        assert_eq!((marker.size.width, marker.size.height), (MARKER_WIDTH, MARKER_HEIGHT));
    }

    #[gpui::test]
    fn picking_a_space_reports_its_id(cx: &mut TestAppContext) {
        let picked = Picked::default();
        let cx = open(cx, None, Rc::clone(&picked));
        click(cx, "rail-item Crumbs");
        assert_eq!(*picked.borrow(), Some(Some("!crumbs:x".to_owned())));
        click(cx, "rail-item Home");
        assert_eq!(*picked.borrow(), Some(None));
    }

    #[gpui::test]
    fn the_rail_is_64_px_wide(cx: &mut TestAppContext) {
        let cx = open(cx, None, Rc::default());
        assert_eq!(cx.debug_bounds("space-rail").unwrap().size.width, WIDTH);
    }
}
