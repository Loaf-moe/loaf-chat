//! The design system's motion: durations, curves, and values that move
//! between them. Under reduced motion every value shows its end state.

#![expect(clippy::float_arithmetic, reason = "curves and transitions are float maths")]

pub mod arrive;
pub mod feel;
mod reduced;
pub mod rise;

use core::time::Duration;
use std::time::Instant;

use alloc::sync::Arc;

use gpui::{App, ElementId, Hsla, Pixels, Rgba, SharedString, Window, px};

pub use reduced::follow_reduced_motion;

/// `duration-quick`: presses, edge colour changes, cross-fades.
pub const DURATION_QUICK: Duration = Duration::from_millis(120);
/// `duration-base`: sinking fills, knobs, card lifts.
pub const DURATION_BASE: Duration = Duration::from_millis(200);
/// `duration-rise`: a fill rising; things arriving.
pub const DURATION_RISE: Duration = Duration::from_millis(360);
/// `duration-slow`: sheets and large surfaces.
pub const DURATION_SLOW: Duration = Duration::from_millis(480);
/// `duration-proof`: one breath of the loading loaf.
pub const DURATION_PROOF: Duration = Duration::from_millis(2400);

/// One of the design system's easing curves, each a CSS cubic-bézier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    /// `ease-out` (0.22, 1, 0.36, 1): presses, colour changes.
    Out,
    /// `ease-rise` (0.2, 0.8, 0.2, 1): fills rising, things arriving.
    Rise,
    /// `ease-in` (0.4, 0, 1, 1): fills sinking, things leaving.
    In,
    /// `ease-spring` (0.34, 1.56, 0.64, 1): knobs and icon presses; overshoots.
    Spring,
}

impl Curve {
    /// The curve's control points: x1, y1, x2, y2.
    const fn points(self) -> [f32; 4] {
        match self {
            Self::Out => [0.22, 1.0, 0.36, 1.0],
            Self::Rise => [0.2, 0.8, 0.2, 1.0],
            Self::In => [0.4, 0.0, 1.0, 1.0],
            Self::Spring => [0.34, 1.56, 0.64, 1.0],
        }
    }

    /// The eased progress at `progress` (0 to 1), as a browser draws the
    /// curve: the bézier's y where its x is `progress`.
    #[must_use]
    pub fn ease(self, progress: f32) -> f32 {
        let [x1, y1, x2, y2] = self.points();
        let along = solve(progress.clamp(0.0, 1.0), x1, x2);
        bezier(along, y1, y2)
    }
}

/// One axis of a cubic bézier from 0 to 1 with inner points `first` and
/// `second`, at `along` (0 to 1).
fn bezier(along: f32, first: f32, second: f32) -> f32 {
    let rest = 1.0 - along;
    3.0 * rest * rest * along * first + 3.0 * rest * along * along * second + along * along * along
}

/// The slope of [`bezier`] at `along`.
fn slope(along: f32, first: f32, second: f32) -> f32 {
    let rest = 1.0 - along;
    3.0 * rest * rest * first + 6.0 * rest * along * (second - first) + 3.0 * along * along * (1.0 - second)
}

/// Where along the curve the x axis (inner points `first`, `second`) reaches
/// `target`: Newton's method, then bisection where the slope is too flat for it.
fn solve(target: f32, first: f32, second: f32) -> f32 {
    let mut along = target;
    for _ in 0_u8..8 {
        let error = bezier(along, first, second) - target;
        if error.abs() < 1e-6 {
            return along;
        }
        let steepness = slope(along, first, second);
        if steepness.abs() < 1e-6 {
            break;
        }
        along -= error / steepness;
    }
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    along = target;
    for _ in 0_u8..32 {
        let reached = bezier(along, first, second);
        if (reached - target).abs() < 1e-6 {
            break;
        }
        if reached < target {
            low = along;
        } else {
            high = along;
        }
        along = f32::midpoint(low, high);
    }
    along
}

/// How a value moves: over how long, along which curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// How long the move takes.
    duration: Duration,
    /// The curve it follows.
    curve: Curve,
}

impl Timing {
    /// A move over `duration` along `curve`.
    #[must_use]
    pub const fn new(duration: Duration, curve: Curve) -> Self {
        Self { duration, curve }
    }
}

/// A value moving toward a target, usually between 0 and 1: how far a fill
/// has risen, how far a press has gone in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    /// Where the current move started.
    from: f32,
    /// Where it ends.
    target: f32,
    /// When it started.
    started: Option<Instant>,
    /// How it moves.
    timing: Timing,
}

impl Transition {
    /// A value resting at `value`.
    #[must_use]
    pub const fn at(value: f32) -> Self {
        Self {
            from: value,
            target: value,
            started: None,
            timing: Timing::new(Duration::ZERO, Curve::Out),
        }
    }

    /// Moves toward `target` from wherever the value is at `now`: with
    /// `rising` when it goes up, `sinking` when it goes down. The same target
    /// again changes nothing.
    pub fn set_target(&mut self, target: f32, rising: Timing, sinking: Timing, now: Instant) {
        if (target - self.target).abs() < f32::EPSILON {
            return;
        }
        let current = self.value(now, false);
        self.timing = if target > current { rising } else { sinking };
        self.from = current;
        self.target = target;
        self.started = Some(now);
    }

    /// Where the move ends.
    #[must_use]
    pub const fn target(&self) -> f32 {
        self.target
    }

    /// How far through its move the value is at `now`, from 0 to 1.
    fn progress(&self, now: Instant) -> f32 {
        let Some(started) = self.started else {
            return 1.0;
        };
        let total = self.timing.duration.as_secs_f32();
        if total <= 0.0 {
            return 1.0;
        }
        (now.saturating_duration_since(started).as_secs_f32() / total).min(1.0)
    }

    /// The value at `now`; the target itself under reduced motion.
    #[must_use]
    pub fn value(&self, now: Instant, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return self.target;
        }
        let eased = self.timing.curve.ease(self.progress(now));
        self.from + (self.target - self.from) * eased
    }

    /// Whether the value is still moving at `now`, so the next frame differs.
    #[must_use]
    pub fn running(&self, now: Instant, reduce_motion: bool) -> bool {
        !reduce_motion && self.progress(now) < 1.0
    }
}

/// The colour `amount` (0 to 1) of the way from `from` to `to`; each end
/// exactly at 0 and 1.
#[must_use]
pub fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    if amount <= 0.0 {
        return from;
    }
    if amount >= 1.0 {
        return to;
    }
    let (start, end) = (Rgba::from(from), Rgba::from(to));
    let blend = |first: f32, second: f32| first + (second - first) * amount;
    Rgba {
        r: blend(start.r, end.r),
        g: blend(start.g, end.g),
        b: blend(start.b, end.b),
        a: blend(start.a, end.a),
    }
    .into()
}

/// The length `amount` (0 to 1, or past it for a spring) of the way from
/// `from` to `to`.
#[must_use]
pub fn along(from: Pixels, to: Pixels, amount: f32) -> Pixels {
    let (start, end) = (f32::from(from), f32::from(to));
    px(start + (end - start) * amount)
}

/// The key for the `part` of the component `id`'s state: unique per
/// component, so two components with the same label keep their own.
#[must_use]
pub fn part_key(id: &ElementId, part: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), SharedString::new_static(part))
}

/// A value following `on`, remembered across frames under `id`: 1 when on,
/// 0 when off, moving with `rising` toward on and `sinking` toward off. It
/// starts where `on` puts it, so nothing moves the first frame.
pub fn use_toggle(
    id: impl Into<ElementId>,
    on: bool,
    rising: Timing,
    sinking: Timing,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    let state = window.use_keyed_state(id, cx, |_, _| Transition::at(target));
    let now = Instant::now();
    let reduce = cx.reduce_motion();
    state.update(cx, |toggle, _| toggle.set_target(target, rising, sinking, now));
    let toggle = *state.read(cx);
    if toggle.running(now, reduce) {
        window.request_animation_frame();
    }
    toggle.value(now, reduce)
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;
    use std::time::Instant;

    use super::*;

    /// `at` plus `millis` milliseconds.
    fn after(at: Instant, millis: u64) -> Instant {
        at.checked_add(Duration::from_millis(millis)).unwrap()
    }

    /// Rising and sinking timings shaped like the rise.
    fn rise() -> (Timing, Timing) {
        (
            Timing::new(DURATION_RISE, Curve::Rise),
            Timing::new(DURATION_BASE, Curve::In),
        )
    }

    #[test]
    fn durations_match_the_design_system() {
        assert_eq!(DURATION_QUICK, Duration::from_millis(120));
        assert_eq!(DURATION_BASE, Duration::from_millis(200));
        assert_eq!(DURATION_RISE, Duration::from_millis(360));
        assert_eq!(DURATION_SLOW, Duration::from_millis(480));
        assert_eq!(DURATION_PROOF, Duration::from_millis(2400));
    }

    #[test]
    fn curves_hit_their_ends() {
        for curve in [Curve::Out, Curve::Rise, Curve::In, Curve::Spring] {
            assert!(curve.ease(0.0).abs() < 1e-4, "{curve:?} at 0");
            assert!((curve.ease(1.0) - 1.0).abs() < 1e-4, "{curve:?} at 1");
        }
    }

    #[test]
    fn spring_overshoots() {
        assert!(Curve::Spring.ease(0.5) > 1.0);
    }

    #[test]
    fn ease_out_matches_css() {
        // cubic-bezier(0.22, 1, 0.36, 1) at x = 0.5, as browsers solve it.
        assert!((Curve::Out.ease(0.5) - 0.9614).abs() < 1e-3, "{}", Curve::Out.ease(0.5));
    }

    #[test]
    fn a_transition_reaches_its_target_at_its_duration() {
        let start = Instant::now();
        let (rising, sinking) = rise();
        let mut hover = Transition::at(0.0);
        hover.set_target(1.0, rising, sinking, start);
        assert!(hover.value(start, false).abs() < 1e-4);
        assert!(hover.running(after(start, 100), false));
        assert!((hover.value(after(start, 360), false) - 1.0).abs() < 1e-4);
        assert!(!hover.running(after(start, 360), false));
    }

    #[test]
    fn retargeting_mid_rise_sinks_from_where_it_is() {
        let start = Instant::now();
        let (rising, sinking) = rise();
        let mut hover = Transition::at(0.0);
        hover.set_target(1.0, rising, sinking, start);
        let midway = after(start, 180);
        let reached = hover.value(midway, false);
        assert!(reached > 0.0 && reached < 1.0, "{reached}");
        hover.set_target(0.0, rising, sinking, midway);
        assert!((hover.value(midway, false) - reached).abs() < 1e-4);
        let later = hover.value(after(midway, 100), false);
        assert!(later < reached, "{later} >= {reached}");
        assert!(hover.value(after(midway, 200), false).abs() < 1e-4);
    }

    #[test]
    fn mixing_lands_on_its_ends() {
        let (from, to) = (gpui::red(), gpui::blue());
        assert_eq!(mix(from, to, 0.0), from);
        assert_eq!(mix(from, to, 1.0), to);
    }

    #[test]
    fn reduced_motion_jumps_to_the_target() {
        let start = Instant::now();
        let (rising, sinking) = rise();
        let mut hover = Transition::at(0.0);
        hover.set_target(1.0, rising, sinking, start);
        assert!((hover.value(after(start, 10), true) - 1.0).abs() < 1e-4);
        assert!(!hover.running(after(start, 10), true));
    }
}
