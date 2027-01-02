//! The design system's Switch: a 44 by 26 toggle that loaf draws itself on
//! every platform. Turning it on slides the knob and rises the accent across
//! the track.

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, white,
};

use crate::ui::focus_ring::focus_ring;
use crate::ui::motion::rise::{RiseFill, rise_timings};
use crate::ui::motion::{Curve, DURATION_BASE, Timing, along, mix, part_key, use_toggle};
use crate::ui::text::TextStyle;
use crate::ui::theme::{OPACITY_DISABLED, RADIUS_FULL, SPACE_3, Scheme};

/// What toggling runs, with the new state.
type OnToggle = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// The knob's gap from the track's edge.
const GAP: f32 = 3.0;
/// The knob's side.
const KNOB: f32 = 20.0;
/// The track's width.
const TRACK_WIDTH: f32 = 44.0;
/// The track's height.
const TRACK_HEIGHT: f32 = 26.0;
/// Where the knob's left edge sits when on: the track's width less the knob
/// and its gap.
const KNOB_ON: f32 = 21.0;

/// A labelled switch for a setting that takes effect at once.
#[derive(IntoElement)]
pub struct Switch {
    /// Identifies it for clicks, its state and tests.
    id: ElementId,
    /// The setting it controls, lowercase: "notifications".
    label: SharedString,
    /// Whether it's on.
    on: bool,
    /// Faded and ignoring clicks.
    disabled: bool,
    /// What toggling runs.
    on_toggle: Option<OnToggle>,
}

impl Switch {
    /// The switch for the setting `label`, `on` or not.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on,
            disabled: false,
            on_toggle: None,
        }
    }

    /// Fades it out; clicks do nothing.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `handler` with the new state when it's clicked.
    #[must_use]
    pub fn on_toggle(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (rising, sinking) = rise_timings();
        let fill = use_toggle(part_key(&self.id, "fill"), self.on, rising, sinking, window, cx);
        let spring = Timing::new(DURATION_BASE, Curve::Spring);
        let knob = use_toggle(part_key(&self.id, "knob"), self.on, spring, spring, window, cx);
        let live = !self.disabled;
        let next = !self.on;
        let (track_name, knob_name) = (self.id.clone(), self.id.clone());
        let focused = focus_ring(&scheme);
        div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(SPACE_3)
            .when(!live, |row| row.opacity(OPACITY_DISABLED))
            .when_some(self.on_toggle.filter(|_| live), |row, handler| {
                row.cursor_pointer()
                    .tab_stop(true)
                    .focus_visible(move |style| style.shadow(focused))
                    .on_click(move |_, window, cx| handler(next, window, cx))
            })
            .child(
                div()
                    .debug_selector(move || format!("switch {track_name} track"))
                    .relative()
                    .flex_none()
                    .w(px(TRACK_WIDTH))
                    .h(px(TRACK_HEIGHT))
                    .rounded(RADIUS_FULL)
                    .child(RiseFill::new(scheme.border_strong, scheme.accent, fill, RADIUS_FULL))
                    .child(
                        div()
                            .debug_selector(move || format!("switch {knob_name} knob"))
                            .absolute()
                            .top(px(GAP))
                            .left(along(px(GAP), px(KNOB_ON), knob))
                            .size(px(KNOB))
                            .rounded(RADIUS_FULL)
                            .bg(mix(white(), scheme.on_accent, knob))
                            .shadow(vec![scheme.shadow_sm.into()]),
                    ),
            )
            .child(TextStyle::Body.apply(div()).text_color(scheme.ink).child(self.label))
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, WindowAppearance, div, px};

    use core::time::Duration;
    use std::thread;

    use super::*;
    use crate::test_support::themed_window;

    /// One switch on, one off.
    struct Settings;

    impl Render for Settings {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(Switch::new("sounds", "sounds", true))
                .child(Switch::new("previews", "previews", false))
        }
    }

    /// Two switches for settings of the same name in different places, the
    /// one that's off drawn first.
    struct TwoSections;

    impl Render for TwoSections {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(Switch::new("work-sounds", "sounds", false))
                .child(Switch::new("home-sounds", "sounds", true))
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn same_named_switches_keep_their_own_state(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| TwoSections);
        cx.run_until_parked();
        // Long enough for a knob's spring to settle.
        thread::sleep(Duration::from_millis(400));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let track = cx.debug_bounds("switch work-sounds track").unwrap();
        let knob = cx.debug_bounds("switch work-sounds knob").unwrap();
        assert_eq!(track.left() + px(3.0), knob.left(), "{track:?} {knob:?}");
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_knob_rests_at_the_end_for_its_state(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Settings);
        cx.run_until_parked();
        for (label, on) in [("sounds", true), ("previews", false)] {
            let track = cx
                .debug_bounds(Box::leak(format!("switch {label} track").into_boxed_str()))
                .unwrap();
            let knob = cx
                .debug_bounds(Box::leak(format!("switch {label} knob").into_boxed_str()))
                .unwrap();
            assert_eq!(track.size.width, px(44.0));
            if on {
                assert_eq!(knob.right() + px(3.0), track.right(), "{label}");
            } else {
                assert_eq!(track.left() + px(3.0), knob.left(), "{label}");
            }
        }
    }
}
