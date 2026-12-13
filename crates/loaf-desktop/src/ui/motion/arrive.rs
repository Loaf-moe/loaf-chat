//! Arriving: fading in while rising `space-2` into place, over
//! `duration-rise` on `ease-rise`. Banners, menus and popovers arrive this way.

use std::time::Instant;

use gpui::{
    AnyElement, App, ElementId, IntoElement, ParentElement as _, Pixels, RenderOnce, Styled as _, Window, div, px,
};

use super::{Curve, DURATION_BASE, DURATION_QUICK, DURATION_RISE, Timing, Transition};
use crate::ui::theme::SPACE_2;

/// How far along its arrival something is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrival {
    /// How solid it is, 0 to 1.
    pub opacity: f32,
    /// How far below its place it sits.
    pub drop: Pixels,
}

impl Arrival {
    /// The arrival at `progress` (0 to 1).
    #[must_use]
    pub fn at(progress: f32) -> Self {
        Self {
            opacity: progress,
            drop: px(f32::from(SPACE_2) * (1.0 - progress)),
        }
    }
}

/// Its child, arriving the first frame it shows.
#[derive(IntoElement)]
pub struct Arrive {
    /// Keys the arrival, so it plays once while the child stays shown.
    id: ElementId,
    /// What arrives.
    child: AnyElement,
}

impl Arrive {
    /// `child` arriving; `id` keeps it arrived across frames.
    pub fn new(id: impl Into<ElementId>, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            child: child.into_any_element(),
        }
    }
}

impl RenderOnce for Arrive {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| {
            let mut arriving = Transition::at(0.0);
            arriving.set_target(
                1.0,
                Timing::new(DURATION_RISE, Curve::Rise),
                Timing::new(DURATION_BASE, Curve::In),
                Instant::now(),
            );
            arriving
        });
        let now = Instant::now();
        let reduce = cx.reduce_motion();
        let arriving = *state.read(cx);
        if arriving.running(now, reduce) {
            window.request_animation_frame();
        }
        let arrival = Arrival::at(arriving.value(now, reduce));
        div()
            .relative()
            .top(arrival.drop)
            .opacity(arrival.opacity)
            .child(self.child)
    }
}

/// A page fading in over `duration-quick` each time its id changes.
#[derive(IntoElement)]
pub struct PageFade {
    /// Names the page: a new id fades in afresh.
    id: ElementId,
    /// The page.
    child: AnyElement,
}

impl PageFade {
    /// `child`, the page named `id`.
    pub fn new(id: impl Into<ElementId>, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            child: child.into_any_element(),
        }
    }
}

impl RenderOnce for PageFade {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let quick = Timing::new(DURATION_QUICK, Curve::Out);
        let state = window.use_keyed_state(self.id, cx, |_, _| {
            let mut fading = Transition::at(0.0);
            fading.set_target(1.0, quick, quick, Instant::now());
            fading
        });
        let now = Instant::now();
        let reduce = cx.reduce_motion();
        let fading = *state.read(cx);
        if fading.running(now, reduce) {
            window.request_animation_frame();
        }
        div().size_full().opacity(fading.value(now, reduce)).child(self.child)
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::px;

    use super::*;
    use crate::ui::theme::SPACE_2;

    #[test]
    fn arrival_starts_clear_and_space_2_below() {
        assert_eq!(
            Arrival::at(0.0),
            Arrival {
                opacity: 0.0,
                drop: SPACE_2
            }
        );
    }

    #[test]
    fn arrival_ends_solid_and_in_place() {
        assert_eq!(
            Arrival::at(1.0),
            Arrival {
                opacity: 1.0,
                drop: px(0.0)
            }
        );
    }
}
