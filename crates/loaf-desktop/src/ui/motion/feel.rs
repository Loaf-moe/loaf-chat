//! How a control feels under the pointer: its hover fill rising and its
//! press going in, remembered across frames.

use std::time::Instant;

use gpui::{App, ElementId, Entity, Pixels, Window, px};

use super::rise::rise_timings;
use super::{Curve, DURATION_BASE, DURATION_QUICK, Timing, Transition};
use crate::ui::theme::Shadow;

/// How far a press draws a button's fill in toward its centre: to 0.985 of
/// its size.
const PRESS_INSET: f32 = 0.015;
/// How far a press springs an icon button in: to 0.9 of its size.
const SPRING_INSET: f32 = 0.1;

/// How far a control's hover fill has risen and its press has gone in.
pub struct Feel {
    /// The hover fill's coverage.
    hover: Transition,
    /// The press, 0 up to 1 down.
    press: Transition,
}

impl Feel {
    /// At rest.
    const fn new() -> Self {
        Self {
            hover: Transition::at(0.0),
            press: Transition::at(0.0),
        }
    }

    /// Rises the hover fill in, or sinks it out.
    pub fn hover(&mut self, hovered: bool) {
        let (rising, sinking) = rise_timings();
        self.hover
            .set_target(if hovered { 1.0 } else { 0.0 }, rising, sinking, Instant::now());
    }

    /// Presses in, or lets go, over `duration-quick`.
    pub fn press(&mut self, pressed: bool) {
        let quick = Timing::new(DURATION_QUICK, Curve::Out);
        self.press
            .set_target(if pressed { 1.0 } else { 0.0 }, quick, quick, Instant::now());
    }

    /// Springs in, or back out, over `duration-base` on `ease-spring`.
    pub fn spring(&mut self, pressed: bool) {
        let spring = Timing::new(DURATION_BASE, Curve::Spring);
        self.press
            .set_target(if pressed { 1.0 } else { 0.0 }, spring, spring, Instant::now());
    }
}

/// The keyed state that remembers the [`Feel`] of the control `id` across
/// frames; notifying it redraws the view.
pub fn use_feel(id: &ElementId, window: &mut Window, cx: &mut App) -> Entity<Feel> {
    window.use_keyed_state(id.clone(), cx, |_, _| Feel::new())
}

/// A control's feel in this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// The hover fill's coverage, 0 to 1.
    pub hover: f32,
    /// How far the press has gone in, 0 to 1.
    pub press: f32,
}

impl Frame {
    /// `feel` now, asking for the next frame while it still moves.
    pub fn now(feel: &Entity<Feel>, window: &Window, cx: &App) -> Self {
        let now = Instant::now();
        let reduce = cx.reduce_motion();
        let feel = feel.read(cx);
        if feel.hover.running(now, reduce) || feel.press.running(now, reduce) {
            window.request_animation_frame();
        }
        Self {
            hover: feel.hover.value(now, reduce),
            press: feel.press.value(now, reduce),
        }
    }

    /// How far a pressed control moves down: 1px at full press.
    #[must_use]
    pub fn press_drop(self) -> Pixels {
        px(self.press)
    }

    /// How far in a pressed control's fill is drawn.
    #[must_use]
    pub fn press_inset(self) -> f32 {
        self.press * PRESS_INSET
    }

    /// How far in a sprung control is drawn.
    #[must_use]
    pub fn spring_inset(self) -> f32 {
        self.press * SPRING_INSET
    }

    /// The scale a sprung control's icon is drawn at.
    #[must_use]
    pub fn spring_scale(self) -> f32 {
        1.0 - self.spring_inset()
    }

    /// How far a hovered card lifts: 2px at full hover.
    #[must_use]
    pub fn lift(self) -> Pixels {
        px(-2.0 * self.hover)
    }

    /// A hovered card's shadow, deepening from `resting` to `lifted`.
    #[must_use]
    pub fn lifted_shadow(self, resting: Shadow, lifted: Shadow) -> Shadow {
        Shadow {
            color: super::mix(resting.color, lifted.color, self.hover),
            y: super::along(resting.y, lifted.y, self.hover),
            blur: super::along(resting.blur, lifted.blur, self.hover),
            inset: resting.inset,
        }
    }

    /// `shadow` dropping away as the press goes in.
    #[must_use]
    pub fn pressed_shadow(self, mut shadow: Shadow) -> Shadow {
        shadow.color = shadow.color.opacity(1.0 - self.press);
        shadow
    }
}
