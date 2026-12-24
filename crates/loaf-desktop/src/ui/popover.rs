//! The design system's Popover: a small floating panel anchored to what
//! opened it, and the ground a Menu floats on. gpui-base's `Popup` measures
//! the anchor, places the panel and keeps it inside the window; opening,
//! closing and the arrival are drawn here.
#![expect(clippy::float_arithmetic, reason = "the arrival is float maths")]

use alloc::rc::Rc;
use core::mem;

use gpui::{
    Anchor, AnyElement, App, ElementId, FocusHandle, Global, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::Popup;

use crate::ui::motion::{Curve, DURATION_BASE, DURATION_RISE, Timing, part_key, use_toggle};
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_LG, RADIUS_XL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, Scheme};

/// How wide a popover is unless told.
const WIDTH: Pixels = px(288.0);

/// What closing runs.
type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;
/// What a key pressed in it runs.
type OnKey = Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;

/// Where the pointer was last pressed.
#[derive(Default)]
struct LastPress {
    /// Whether it landed in a popover.
    in_a_popover: bool,
}

impl Global for LastPress {}

/// What makes the element it is given the anchor of something that floats
/// by it, and returns the two together.
pub type Anchoring = Rc<dyn Fn(AnyElement, &mut Window, &mut App) -> AnyElement>;

/// Which side of its anchor a popover opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    /// Under the anchor.
    #[default]
    Below,
    /// Over the anchor.
    Above,
}

/// How a popover lines up with its anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alignment {
    /// Their left edges meet.
    #[default]
    Start,
    /// Their centres meet.
    Centre,
}

/// What a popover is drawn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ground {
    /// A panel of controls: `radius-xl`, `space-4` padding, `space-3`
    /// between its parts.
    Panel,
    /// A Menu's rows: `radius-lg`, `space-1` padding around them.
    Menu,
}

/// What a popover remembers across frames.
struct Held {
    /// Whether it was open at the last frame.
    open: bool,
    /// Holds the focus while it is open, so Escape reaches it.
    focus: FocusHandle,
    /// What had the focus before it opened.
    before: Option<FocusHandle>,
    /// Whether the pointer was pressed outside it and hasn't let go.
    pressed_outside: bool,
}

impl Held {
    /// Takes the focus as it opens, and gives it back as it closes if it
    /// still has it.
    fn follow(&mut self, open: bool, window: &mut Window, cx: &mut App) {
        if open == self.open {
            return;
        }
        self.open = open;
        self.pressed_outside = false;
        if open {
            self.before = window.focused(cx);
            self.focus.focus(window, cx);
            return;
        }
        if self.focus.contains_focused(window, cx) {
            match self.before.take() {
                Some(before) => before.focus(window, cx),
                None => window.blur(cx),
            }
        }
    }
}

/// A floating panel anchored to the element that opens it.
#[derive(IntoElement)]
pub struct Popover {
    /// What it is: how its state is kept and how tests find it.
    name: SharedString,
    /// The element it is anchored to, drawn in the page.
    anchor: AnyElement,
    /// Whether the anchor fills the width it is given.
    anchor_fills: bool,
    /// Whether it is open.
    open: bool,
    /// What it is drawn as.
    ground: Ground,
    /// Which side of the anchor it opens on.
    side: Side,
    /// How it lines up with the anchor.
    alignment: Alignment,
    /// How far from the anchor it sits.
    gap: Pixels,
    /// How wide it is.
    width: Pixels,
    /// How far right of the anchor's left edge it starts.
    inset: Pixels,
    /// What it holds.
    parts: Vec<AnyElement>,
    /// What a click outside it or Escape runs.
    on_close: Option<OnClose>,
    /// What any other key pressed in it runs.
    on_key: Option<OnKey>,
}

impl Popover {
    /// A closed panel named `name`, 288px wide, that opens `space-2` under
    /// `anchor` with their left edges together.
    pub fn new(name: impl Into<SharedString>, anchor: impl IntoElement) -> Self {
        Self {
            name: name.into(),
            anchor: anchor.into_any_element(),
            anchor_fills: false,
            open: false,
            ground: Ground::Panel,
            side: Side::Below,
            alignment: Alignment::Start,
            gap: SPACE_2,
            width: WIDTH,
            inset: px(0.0),
            parts: Vec::new(),
            on_close: None,
            on_key: None,
        }
    }

    /// A closed Menu's ground named `name`, `width` wide, that opens
    /// `space-1` under `anchor`, which fills the width it is given.
    pub fn menu(name: impl Into<SharedString>, anchor: impl IntoElement, width: Pixels) -> Self {
        Self {
            ground: Ground::Menu,
            gap: SPACE_1,
            width,
            anchor_fills: true,
            ..Self::new(name, anchor)
        }
    }

    /// Has the anchor fill the width it is given.
    #[must_use]
    pub const fn fill_width(mut self) -> Self {
        self.anchor_fills = true;
        self
    }

    /// Opens it, or closes it.
    #[must_use]
    pub const fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Opens it on `side` of the anchor.
    #[must_use]
    pub const fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Lines it up with the anchor as `alignment` says.
    #[must_use]
    pub const fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Makes it `width` wide.
    #[must_use]
    pub const fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// Starts it `inset` right of where it lines up with the anchor.
    #[must_use]
    pub const fn inset(mut self, inset: Pixels) -> Self {
        self.inset = inset;
        self
    }

    /// Runs `handler` on a click outside it and on Escape: the handler
    /// closes it.
    #[must_use]
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }

    /// Runs `handler` on every key but Escape pressed while it is open.
    #[must_use]
    pub fn on_key(mut self, handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_key = Some(Rc::new(handler));
        self
    }

    /// Adds `part` under the parts it already holds.
    #[must_use]
    pub fn child(mut self, part: impl IntoElement) -> Self {
        self.parts.push(part.into_any_element());
        self
    }

    /// The corner of the popover that meets the anchor.
    const fn corner(&self) -> Anchor {
        match (self.side, self.alignment) {
            (Side::Below, Alignment::Start) => Anchor::TopLeft,
            (Side::Below, Alignment::Centre) => Anchor::TopCenter,
            (Side::Above, Alignment::Start) => Anchor::BottomLeft,
            (Side::Above, Alignment::Centre) => Anchor::BottomCenter,
        }
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let id = ElementId::from(SharedString::from(format!("popover {}", self.name)));
        let held = window.use_keyed_state(id.clone(), cx, |_, cx| Held {
            open: false,
            focus: cx.focus_handle(),
            before: None,
            pressed_outside: false,
        });
        let open = self.open;
        held.update(cx, |held, cx| held.follow(open, window, cx));
        let focus = held.read(cx).focus.clone();
        // It fades in while rising `space-2`, and fades out where it is.
        let arrival = use_toggle(
            part_key(&id, "arrival"),
            open,
            Timing::new(DURATION_RISE, Curve::Rise),
            Timing::new(DURATION_BASE, Curve::In),
            window,
            cx,
        );
        let corner = self.corner();
        let popup = Popup::new(id, self.anchor)
            .anchor(corner)
            .offset(self.gap)
            .when(self.anchor_fills, gpui::Styled::w_full);
        if !open && arrival <= 0.0 {
            return popup;
        }

        let drop = if open {
            px(f32::from(SPACE_2) * (1.0 - arrival))
        } else {
            px(0.0)
        };
        // Opacity fades each part on its own, so the shadow would show
        // through the fading ground: it comes in last.
        let mut shadow = scheme.shadow_md;
        shadow.color = shadow.color.opacity(arrival * arrival * arrival);
        let name = self.name;
        let (on_close, on_key) = (self.on_close, self.on_key);
        let surface = div()
            .debug_selector(move || format!("popover {name}"))
            .track_focus(&focus)
            .relative()
            .top(drop)
            .left(self.inset)
            .w(self.width)
            .flex()
            .flex_col()
            .bg(scheme.surface)
            .border(LINE_HAIRLINE)
            .border_color(scheme.border)
            .shadow(vec![shadow.into()])
            .opacity(arrival)
            .map(|surface| match self.ground {
                Ground::Panel => surface.rounded(RADIUS_XL).p(SPACE_4).gap(SPACE_3),
                Ground::Menu => surface.rounded(RADIUS_LG).p(SPACE_1),
            })
            .when(open, |surface| {
                let (pressed, released, kept) = (held.clone(), held.clone(), held);
                let closes = |on_close: Option<OnClose>, held: gpui::Entity<Held>| {
                    move |_: &gpui::MouseUpEvent, window: &mut Window, cx: &mut App| {
                        let was_pressed = held.update(cx, |held, _| mem::take(&mut held.pressed_outside));
                        // A press in a popover in front of this one, as a
                        // Select's menu in a panel is, is no press outside.
                        let outside = was_pressed && !cx.default_global::<LastPress>().in_a_popover;
                        if let Some(close) = on_close.clone().filter(|_| outside) {
                            // After the click this release ends, so a click
                            // on the control that toggles it closes it once.
                            window.defer(cx, move |window, cx| close(window, cx));
                        }
                    }
                };
                let escape = on_close.clone();
                surface
                    // Popovers hear a press from the back one to the front
                    // one: the last to answer says where it landed.
                    .capture_any_mouse_down(|_, _, cx| cx.default_global::<LastPress>().in_a_popover = true)
                    .on_mouse_down_out(move |_, _, cx| {
                        cx.default_global::<LastPress>().in_a_popover = false;
                        pressed.update(cx, |held, _| held.pressed_outside = true);
                    })
                    .on_mouse_up_out(MouseButton::Left, closes(on_close.clone(), released.clone()))
                    .on_mouse_up_out(MouseButton::Right, closes(on_close, released))
                    .capture_any_mouse_up(move |_, _, cx| kept.update(cx, |held, _| held.pressed_outside = false))
                    .on_key_down(move |event, window, cx| {
                        if event.keystroke.key != "escape" {
                            if let Some(on_key) = &on_key {
                                on_key(event, window, cx);
                            }
                            return;
                        }
                        if let Some(close) = &escape {
                            close(window, cx);
                        }
                        cx.stop_propagation();
                    })
            })
            .children(self.parts);
        popup.content(surface)
    }
}

#[cfg(test)]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
mod unit_tests {
    use gpui::{Context, Entity, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance, point};

    use super::*;
    use crate::test_support::{bounds, draw_frame, themed_window};
    use crate::ui::button::Button;

    /// A popover over a 100px anchor in the middle of the window, with the
    /// button that toggles it beside the anchor.
    struct Page {
        /// Whether it is open.
        open: bool,
        /// Which side it opens on.
        side: Side,
        /// How it lines up.
        alignment: Alignment,
        /// How many times it asked to close.
        closes: u32,
    }

    impl Render for Page {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity();
            let toggling = page.clone();
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(SPACE_4)
                .child(Button::new("toggle", "toggle").on_click(move |_, _, cx| {
                    toggling.update(cx, |page, cx| {
                        page.open = !page.open;
                        cx.notify();
                    });
                }))
                .child(
                    Popover::new(
                        "volume",
                        div().debug_selector(|| "anchor".to_owned()).w(px(100.0)).h(px(20.0)),
                    )
                    .open(self.open)
                    .side(self.side)
                    .alignment(self.alignment)
                    .on_close(move |_, cx| {
                        page.update(cx, |page, cx| {
                            page.open = false;
                            page.closes = page.closes.saturating_add(1);
                            cx.notify();
                        });
                    })
                    .child(div().debug_selector(|| "part".to_owned()).h(px(40.0))),
                )
        }
    }

    /// Opens the page with its popover open on `side`, lined up as
    /// `alignment` says, with reduced motion so it arrives at once.
    fn open(cx: &mut TestAppContext, side: Side, alignment: Alignment) -> (Entity<Page>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (page, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Page {
            open: true,
            side,
            alignment,
            closes: 0,
        });
        cx.run_until_parked();
        draw_frame(cx);
        (page, cx)
    }

    #[gpui::test]
    fn it_opens_under_its_anchor_with_their_left_edges_together(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, Side::Below, Alignment::Start);
        let (anchor, popover) = (bounds(cx, "anchor"), bounds(cx, "popover volume"));

        assert_eq!(popover.top(), anchor.bottom() + SPACE_2);
        assert_eq!(popover.left(), anchor.left());
        assert_eq!(popover.size.width, px(288.0));
        // Its part sits inside the edge and the `space-4` padding.
        assert_eq!(bounds(cx, "part").left(), popover.left() + SPACE_4 + px(1.0));
    }

    #[gpui::test]
    fn above_and_centred_it_sits_over_the_middle_of_its_anchor(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, Side::Above, Alignment::Centre);
        let (anchor, popover) = (bounds(cx, "anchor"), bounds(cx, "popover volume"));

        assert_eq!(popover.bottom(), anchor.top() - SPACE_2);
        assert_eq!(popover.center().x, anchor.center().x);
    }

    /// An open popover holding another whose part hangs under the outer
    /// one's edge.
    struct Nested {
        /// How many times the outer one asked to close.
        closes: u32,
    }

    impl Render for Nested {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity();
            let inner = Popover::new("inner", div().debug_selector(|| "inner anchor".to_owned()).h(px(20.0)))
                .open(true)
                .child(div().debug_selector(|| "inner part".to_owned()).h(px(120.0)));
            div().size_full().flex().items_start().justify_center().child(
                Popover::new("outer", div().w(px(100.0)).h(px(20.0)))
                    .open(true)
                    .on_close(move |_, cx| page.update(cx, |page, _| page.closes = page.closes.saturating_add(1)))
                    .child(inner),
            )
        }
    }

    #[gpui::test]
    fn a_click_in_a_popover_it_holds_doesnt_close_it(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (page, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Nested { closes: 0 });
        cx.run_until_parked();
        // Each is placed a frame after its anchor is measured.
        for _ in 0_u8..3 {
            draw_frame(cx);
        }
        let (outer, part) = (bounds(cx, "popover outer"), bounds(cx, "inner part"));
        let under = point(part.center().x, part.bottom() - px(4.0));
        assert!(under.y > outer.bottom(), "the inner part hangs under the outer popover");

        cx.simulate_click(under, Modifiers::none());
        cx.run_until_parked();

        assert_eq!(page.read_with(cx, |page, _| page.closes), 0);
    }

    #[gpui::test]
    fn an_inset_starts_it_right_of_its_anchors_edge(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Inset);
        cx.run_until_parked();
        draw_frame(cx);

        assert_eq!(bounds(cx, "popover row").left(), bounds(cx, "row").left() + px(40.0));
        assert_eq!(bounds(cx, "popover row").size.width, px(240.0));
    }

    /// An open popover 240px wide, 40px in from its anchor's edge.
    struct Inset;

    impl Render for Inset {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().p(px(40.0)).child(
                Popover::new(
                    "row",
                    div().debug_selector(|| "row".to_owned()).w(px(200.0)).h(px(32.0)),
                )
                .open(true)
                .inset(px(40.0))
                .width(px(240.0)),
            )
        }
    }

    #[gpui::test]
    fn closed_it_draws_nothing(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, Side::Below, Alignment::Start);

        page.update(cx, |page, cx| {
            page.open = false;
            cx.notify();
        });
        cx.run_until_parked();

        assert!(cx.debug_bounds("popover volume").is_none());
        assert!(cx.debug_bounds("anchor").is_some());
    }

    #[gpui::test]
    fn a_click_outside_closes_it(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, Side::Below, Alignment::Start);

        cx.simulate_click(point(px(5.0), px(5.0)), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(page.read_with(cx, |page, _| (page.open, page.closes)), (false, 1));
        assert!(cx.debug_bounds("popover volume").is_none());
    }

    #[gpui::test]
    fn a_click_inside_keeps_it_open(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, Side::Below, Alignment::Start);
        let inside = bounds(cx, "part").center();

        cx.simulate_click(inside, Modifiers::none());
        cx.run_until_parked();

        assert_eq!(page.read_with(cx, |page, _| (page.open, page.closes)), (true, 0));
    }

    #[gpui::test]
    fn a_press_inside_let_go_outside_keeps_it_open(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, Side::Below, Alignment::Start);
        let inside = bounds(cx, "part").center();

        cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(point(px(5.0), px(5.0)), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();

        assert!(page.read_with(cx, |page, _| page.open));
    }

    #[gpui::test]
    fn a_click_on_the_control_that_toggles_it_closes_it(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, Side::Below, Alignment::Start);
        let toggle = bounds(cx, "button toggle").center();

        cx.simulate_click(toggle, Modifiers::none());
        cx.run_until_parked();
        assert!(!page.read_with(cx, |page, _| page.open));

        cx.simulate_click(toggle, Modifiers::none());
        cx.run_until_parked();
        assert!(page.read_with(cx, |page, _| page.open));
    }

    #[gpui::test]
    fn escape_closes_it(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, Side::Below, Alignment::Start);

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();

        assert_eq!(page.read_with(cx, |page, _| (page.open, page.closes)), (false, 1));
    }
}
