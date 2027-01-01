//! The design system's Slider: one value on a track, with its percentage
//! beside it. It runs on gpui-base's slider parts, which map the pointer
//! and the keys to a value.
#![expect(
    clippy::float_arithmetic,
    clippy::arithmetic_side_effects,
    reason = "the slider parts take values, and place the thumb, as floats and small pixel sizes"
)]

use alloc::rc::Rc;

use crate::ui::icon::IconName;
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Pixels, RenderOnce, SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
    relative, white,
};
use gpui_base::slider::{Slider as SliderParts, SliderEvent, SliderIndicator, SliderState, SliderThumb, SliderTrack};
use gpui_component::Icon;

use crate::ui::focus_ring::focus_ring;
use crate::ui::fonts;
use crate::ui::motion::{Curve, DURATION_QUICK, Timing, part_key, use_toggle};
use crate::ui::theme::{ICON_SM, LINE_HAIRLINE, OPACITY_DISABLED, RADIUS_FULL, SPACE_2, Scheme};

/// How tall the row is.
const ROW_HEIGHT: Pixels = px(24.0);
/// How thick the track is.
const TRACK_HEIGHT: Pixels = px(4.0);
/// The thumb's width and height at rest.
const THUMB_SIZE: f32 = 16.0;
/// How much of its size a pressed thumb grows by.
const THUMB_GROWTH: f32 = 0.15;
/// The notch's width.
const NOTCH_WIDTH: Pixels = px(2.0);
/// The notch's height.
const NOTCH_HEIGHT: Pixels = px(12.0);
/// How wide the value's text is.
const VALUE_WIDTH: Pixels = px(38.0);
/// The notch catches a dragged thumb within one part in this many of the
/// range: 2%.
const CATCH_PARTS: u16 = 50;

/// What a new value runs.
type OnChange = Rc<dyn Fn(u8, &mut Window, &mut App)>;

/// `value` as the whole number at or under it, from 0 to `top`.
fn whole(value: f32, top: u8) -> u8 {
    (0..=top)
        .rev()
        .find(|&step| f32::from(step) <= value + 0.5)
        .unwrap_or_default()
}

/// Whether a thumb dragged to `value` is caught by a notch at `notch`, on
/// a slider that ends at `top`.
fn is_caught(value: u8, notch: u8, top: u8) -> bool {
    u16::from(value.abs_diff(notch)).saturating_mul(CATCH_PARTS) <= u16::from(top)
}

/// How far along a track that ends at `top` the `value` is, 0 to 1.
fn share(value: u8, top: u8) -> f32 {
    if top == 0 {
        0.0
    } else {
        f32::from(value) / f32::from(top)
    }
}

/// What a slider remembers across frames.
struct Held {
    /// The slider parts' state: where the thumb is, and the track's
    /// place.
    state: Entity<SliderState>,
    /// The value the thumb stands at.
    value: u8,
    /// The value it was last given to show.
    shown: u8,
    /// The value it ends at.
    top: u8,
    /// Where its notch is.
    notch: Option<u8>,
    /// Whether the pointer is pressed on it.
    pressed: bool,
    /// What a new value runs.
    on_change: Option<OnChange>,
    /// Follows the parts' state.
    _events: Subscription,
}

impl Held {
    /// A slider from 0 to `top` whose thumb stands at `value`.
    fn new(value: u8, top: u8, window: &Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(f32::from(top))
                .step(1.0)
                .default_value(f32::from(value))
        });
        let events = cx.subscribe_in(&state, window, |held, _, event: &SliderEvent, window, cx| {
            if let SliderEvent::Change(moved) = event {
                held.move_thumb(moved.end(), window, cx);
            }
        });
        Self {
            state,
            value,
            shown: value,
            top,
            notch: None,
            pressed: false,
            on_change: None,
            _events: events,
        }
    }

    /// Stands the thumb at `value`.
    fn stand_at(&mut self, value: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.value = value;
        self.state
            .update(cx, |state, cx| state.set_value(f32::from(value), window, cx));
    }

    /// Takes the value `moved` the pointer or a key moved the thumb to: a
    /// dragged thumb is caught by the notch, and a new value is reported.
    fn move_thumb(&mut self, moved: f32, window: &mut Window, cx: &mut Context<Self>) {
        let moved = whole(moved, self.top);
        let caught = self
            .notch
            .filter(|&notch| self.pressed && is_caught(moved, notch, self.top));
        let value = caught.unwrap_or(moved);
        if value == self.value {
            if value != moved {
                self.stand_at(value, window, cx);
            }
            return;
        }
        self.stand_at(value, window, cx);
        if let Some(report) = self.on_change.clone() {
            report(value, window, cx);
        }
    }

    /// Shows `value`, as the slider was given it. While the pointer drags
    /// the thumb, the thumb stays under the pointer.
    fn show(&mut self, value: u8, window: &mut Window, cx: &mut Context<Self>) {
        if value != self.shown && value != self.value && !self.pressed {
            self.stand_at(value, window, cx);
        }
        self.shown = value;
    }

    /// Presses the pointer on it, or lets go.
    fn press(&mut self, pressed: bool, cx: &mut Context<Self>) {
        if self.pressed != pressed {
            self.pressed = pressed;
            cx.notify();
        }
    }
}

/// One value from 0 to a top, set by dragging, clicking or the keys.
#[derive(IntoElement)]
pub struct Slider {
    /// What it sets: its label, and how tests find it.
    name: SharedString,
    /// The value it shows.
    value: u8,
    /// The value it ends at.
    top: u8,
    /// The icon before the track.
    icon: Option<IconName>,
    /// Where its notch is.
    notch: Option<u8>,
    /// Faded, and moved by nothing.
    disabled: bool,
    /// What a new value runs.
    on_change: Option<OnChange>,
}

impl Slider {
    /// A slider named `name`, from 0 to `top` percent, showing `value`.
    pub fn new(name: impl Into<SharedString>, value: u8, top: u8) -> Self {
        Self {
            name: name.into(),
            value: value.min(top),
            top,
            icon: None,
            notch: None,
            disabled: false,
            on_change: None,
        }
    }

    /// Leads the row with `icon`.
    #[must_use]
    pub const fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Marks `value` on the track; a dragged thumb is caught there.
    #[must_use]
    pub const fn notch(mut self, value: u8) -> Self {
        self.notch = Some(value);
        self
    }

    /// Fades it out; nothing moves it.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `handler` with each new value, while the thumb is dragged too.
    #[must_use]
    pub fn on_change(mut self, handler: impl Fn(u8, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Slider {
    #[expect(clippy::too_many_lines, reason = "one element tree, read top to bottom")]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let id = gpui::ElementId::from(SharedString::from(format!("slider {}", self.name)));
        let (value, top, notch, live) = (self.value, self.top, self.notch, !self.disabled);
        let held = window.use_keyed_state(id.clone(), cx, |window, cx| Held::new(value, top, window, cx));
        let on_change = self.on_change.clone();
        held.update(cx, |held, cx| {
            held.notch = notch;
            held.on_change = on_change;
            held.show(value, window, cx);
        });
        let (state, standing, pressed) = {
            let held = held.read(cx);
            (held.state.clone(), held.value, held.pressed)
        };
        let focus = window
            .use_keyed_state(part_key(&id, "focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let ringed = live && focus.is_focused(window) && window.last_input_was_keyboard();
        let quick = Timing::new(DURATION_QUICK, Curve::Out);
        let growth = use_toggle(part_key(&id, "press"), pressed && live, quick, quick, window, cx);
        let thumb_size = px(THUMB_SIZE * (1.0 + THUMB_GROWTH * growth));
        let at = relative(share(standing, top));
        let name = self.name;
        let selector = |part: &'static str| {
            let name = name.clone();
            move || format!("slider {name} {part}")
        };
        let mut thumb_shadows = if ringed { focus_ring(&scheme) } else { Vec::new() };
        thumb_shadows.push(scheme.shadow_sm.into());
        let (down, up, out) = (held.clone(), held.clone(), held);
        let row_name = name.clone();

        div()
            .debug_selector(move || format!("slider {row_name}"))
            .w_full()
            .h(ROW_HEIGHT)
            .flex()
            .items_center()
            .gap(SPACE_2)
            .when(!live, |row| row.opacity(OPACITY_DISABLED))
            .when(live, |row| {
                row.capture_any_mouse_down(move |_, _, cx| down.update(cx, |held, cx| held.press(true, cx)))
                    .capture_any_mouse_up(move |_, _, cx| up.update(cx, |held, cx| held.press(false, cx)))
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        out.update(cx, |held, cx| held.press(false, cx));
                    })
            })
            .when_some(self.icon, |row, icon| {
                row.child(
                    div()
                        .flex_none()
                        .size(ICON_SM)
                        .child(Icon::new(icon).size(ICON_SM).text_color(scheme.ink_muted)),
                )
            })
            .child(
                SliderParts::new(&state)
                    .disabled(!live)
                    .accessibility_label(name.clone())
                    .when(live, |parts| parts.track_focus(&focus.tab_stop(true)))
                    .flex_1()
                    .min_w_0()
                    .child(
                        SliderTrack::new(&state)
                            .disabled(!live)
                            .flex()
                            .items_center()
                            .w_full()
                            .h(ROW_HEIGHT)
                            .when(live, gpui::Styled::cursor_pointer)
                            .child(
                                SliderIndicator::new(&state)
                                    .debug_selector(selector("track"))
                                    .relative()
                                    .w_full()
                                    .h(TRACK_HEIGHT)
                                    .rounded(RADIUS_FULL)
                                    .bg(scheme.border_strong)
                                    .child(
                                        div()
                                            .debug_selector(selector("fill"))
                                            .absolute()
                                            .left_0()
                                            .top_0()
                                            .bottom_0()
                                            .w(at)
                                            .rounded(RADIUS_FULL)
                                            .bg(scheme.accent),
                                    )
                                    .when_some(notch, |track, notch| {
                                        track.child(
                                            div()
                                                .debug_selector(selector("notch"))
                                                .absolute()
                                                .top(-(NOTCH_HEIGHT - TRACK_HEIGHT) / 2.0)
                                                .left(relative(share(notch, top)))
                                                .ml(-NOTCH_WIDTH / 2.0)
                                                .w(NOTCH_WIDTH)
                                                .h(NOTCH_HEIGHT)
                                                .rounded(px(1.0))
                                                .bg(scheme.border_strong),
                                        )
                                    })
                                    .child(
                                        SliderThumb::new(&state)
                                            .disabled(!live)
                                            .absolute()
                                            .top((TRACK_HEIGHT - thumb_size) / 2.0)
                                            .left(at)
                                            .ml(-thumb_size / 2.0)
                                            .size(thumb_size)
                                            .child(
                                                div()
                                                    .debug_selector(selector("thumb"))
                                                    .size_full()
                                                    .rounded(RADIUS_FULL)
                                                    .border(LINE_HAIRLINE)
                                                    .border_color(scheme.border_strong)
                                                    .bg(white())
                                                    .shadow(thumb_shadows),
                                            ),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .debug_selector(selector("value"))
                    .flex_none()
                    .w(VALUE_WIDTH)
                    .flex()
                    .justify_end()
                    .font_family(fonts::BODY)
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(scheme.ink_muted)
                    .child(format!("{standing}%")),
            )
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::RefCell;

    use gpui::{
        Bounds, Context, Modifiers, MouseButton, Point, Render, TestAppContext, VisualTestContext, WindowAppearance,
        point,
    };

    use super::*;
    use crate::test_support::{bounds, themed_window};

    /// A slider 260px wide, keeping every value it reports.
    struct Page {
        /// The value it gives the slider.
        value: u8,
        /// The value the slider ends at.
        top: u8,
        /// Where the notch is.
        notch: Option<u8>,
        /// Whether it is disabled.
        disabled: bool,
        /// Whether a reported value becomes the given value.
        follows: bool,
        /// Every value reported.
        reported: Rc<RefCell<Vec<u8>>>,
    }

    impl Render for Page {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let reported = Rc::clone(&self.reported);
            let page = cx.entity();
            let follows = self.follows;
            let slider = Slider::new("volume", self.value, self.top)
                .icon(IconName::Volume2)
                .disabled(self.disabled)
                .on_change(move |value, _, cx| {
                    reported.borrow_mut().push(value);
                    if follows {
                        page.update(cx, |page, cx| {
                            page.value = value;
                            cx.notify();
                        });
                    }
                });
            div().w(px(260.0)).child(match self.notch {
                Some(notch) => slider.notch(notch),
                None => slider,
            })
        }
    }

    /// A page whose slider shows `value` of `top`.
    fn page(value: u8, top: u8) -> Page {
        Page {
            value,
            top,
            notch: None,
            disabled: false,
            follows: true,
            reported: Rc::default(),
        }
    }

    /// Opens `page`, and returns it with the values it reports.
    fn open(cx: &mut TestAppContext, page: Page) -> (Entity<Page>, Rc<RefCell<Vec<u8>>>, &mut VisualTestContext) {
        let reported = Rc::clone(&page.reported);
        let (view, cx) = themed_window(cx, WindowAppearance::Light, |_, _| page);
        cx.run_until_parked();
        (view, reported, cx)
    }

    /// The point `share` of the way along `track`.
    fn along(track: Bounds<Pixels>, share: f32) -> Point<Pixels> {
        point(track.left() + track.size.width * share, track.center().y)
    }

    /// Asserts the thumb's centre sits within a pixel of `share` of the way
    /// along `track`: a pressed thumb's edges snap to half pixels as it grows.
    fn assert_thumb_at(cx: &mut VisualTestContext, track: Bounds<Pixels>, share: f32) {
        let thumb = bounds(cx, "slider volume thumb").center().x;
        let wanted = along(track, share).x;
        assert!(
            (thumb - wanted).abs() <= px(1.0),
            "thumb at {thumb:?}, wanted {wanted:?}"
        );
    }

    #[gpui::test]
    fn a_click_on_the_track_reports_the_value_there(cx: &mut TestAppContext) {
        let (_, reported, cx) = open(cx, page(80, 100));
        let track = bounds(cx, "slider volume track");

        cx.simulate_click(along(track, 0.5), Modifiers::none());

        assert_eq!(*reported.borrow(), [50]);
        assert_eq!(bounds(cx, "slider volume fill").size.width, track.size.width * 0.5);
        assert!(cx.debug_bounds("slider volume value").is_some());
    }

    #[gpui::test]
    fn dragging_the_slider_reports_the_value(cx: &mut TestAppContext) {
        let (_, reported, cx) = open(cx, page(50, 100));
        let track = bounds(cx, "slider volume track");
        let thumb = bounds(cx, "slider volume thumb").center();

        cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::none());
        for share in [0.55, 0.6, 0.75] {
            cx.simulate_mouse_move(along(track, share), MouseButton::Left, Modifiers::none());
        }
        cx.simulate_mouse_up(along(track, 0.75), MouseButton::Left, Modifiers::none());

        assert_eq!(reported.borrow().last(), Some(&75));
        assert_thumb_at(cx, track, 0.75);
    }

    #[gpui::test]
    fn a_dragged_thumb_stays_under_the_pointer_while_the_given_value_lags(cx: &mut TestAppContext) {
        let lagging = Page {
            follows: false,
            ..page(50, 100)
        };
        let (_, _, cx) = open(cx, lagging);
        let track = bounds(cx, "slider volume track");

        cx.simulate_click(along(track, 0.25), Modifiers::none());

        assert_thumb_at(cx, track, 0.25);
    }

    #[gpui::test]
    fn a_new_given_value_moves_the_thumb(cx: &mut TestAppContext) {
        let (view, reported, cx) = open(cx, page(50, 100));
        let track = bounds(cx, "slider volume track");

        view.update(cx, |page, cx| {
            page.value = 20;
            cx.notify();
        });
        cx.run_until_parked();

        assert_thumb_at(cx, track, 0.2);
        assert!(reported.borrow().is_empty());
    }

    #[gpui::test]
    fn a_disabled_slider_reports_nothing(cx: &mut TestAppContext) {
        let disabled = Page {
            disabled: true,
            ..page(80, 100)
        };
        let (_, reported, cx) = open(cx, disabled);
        let track = bounds(cx, "slider volume track");

        cx.simulate_click(along(track, 0.5), Modifiers::none());
        cx.update(Window::focus_next);
        cx.simulate_keystrokes("left");

        assert!(reported.borrow().is_empty());
        assert_eq!(bounds(cx, "slider volume fill").size.width, track.size.width * 0.8);
    }

    #[gpui::test]
    fn the_notch_sits_at_its_value(cx: &mut TestAppContext) {
        let notched = Page {
            notch: Some(100),
            ..page(140, 200)
        };
        let (_, _, cx) = open(cx, notched);
        let track = bounds(cx, "slider volume track");
        let notch = bounds(cx, "slider volume notch");

        assert_eq!(notch.center().x, along(track, 0.5).x);
        assert_eq!((notch.size.width, notch.size.height), (px(2.0), px(12.0)));
        assert_eq!(notch.center().y, track.center().y);
    }

    #[gpui::test]
    fn the_notch_catches_a_thumb_dragged_within_2_percent(cx: &mut TestAppContext) {
        let notched = Page {
            notch: Some(100),
            ..page(140, 200)
        };
        let (_, reported, cx) = open(cx, notched);
        let track = bounds(cx, "slider volume track");

        // 104 of 200 is inside the catch; 120 is outside it, and clear of
        // the thumb.
        cx.simulate_click(along(track, 0.52), Modifiers::none());
        assert_eq!(*reported.borrow(), [100]);
        assert_thumb_at(cx, track, 0.5);
        cx.simulate_click(along(track, 0.6), Modifiers::none());
        assert_eq!(*reported.borrow(), [100, 120]);
    }

    #[gpui::test]
    fn the_keys_step_past_the_notch(cx: &mut TestAppContext) {
        let notched = Page {
            notch: Some(100),
            ..page(100, 200)
        };
        let (_, reported, cx) = open(cx, notched);

        cx.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        cx.simulate_keystrokes("right pageup left home end");

        assert_eq!(*reported.borrow(), [101, 111, 110, 0, 200]);
    }

    #[gpui::test]
    fn a_pressed_thumb_grows(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, _, cx) = open(cx, page(50, 100));
        let thumb = bounds(cx, "slider volume thumb");
        assert_eq!(thumb.size.width, px(16.0));

        cx.simulate_mouse_down(thumb.center(), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        // 18.4px, drawn on whole and half pixels.
        assert_eq!(bounds(cx, "slider volume thumb").size.width, px(18.5));

        cx.simulate_mouse_up(thumb.center(), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(bounds(cx, "slider volume thumb").size.width, px(16.0));
    }

    #[test]
    fn a_value_is_the_nearest_whole_inside_the_range() {
        assert_eq!(whole(49.6, 100), 50);
        assert_eq!(whole(49.4, 100), 49);
        assert_eq!(whole(-3.0, 100), 0);
        assert_eq!(whole(250.0, 200), 200);
    }
}
