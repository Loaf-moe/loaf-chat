//! The loading loaf: a faint mark with the full-colour mark rising inside
//! it from the bottom-right corner, the dot first, then holding and fading.
//! One loop is `duration-proof`. Under reduced motion it holds still in
//! full colour. GPUI clips only to rectangles, so the risen circle is drawn
//! as rows one device pixel tall.

#![expect(clippy::float_arithmetic, reason = "the loop and its circle are float maths")]

use core::f32::consts::SQRT_2;
use core::iter;
use core::time::Duration;
use std::time::Instant;

use gpui::{
    App, Bounds, ContentMask, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    Styled as _, Window, canvas, div, point, px, size,
};

use crate::ui::logo::{mark_size, paint_mark};
use crate::ui::motion::{Curve, DURATION_PROOF};
use crate::ui::theme::Scheme;

/// The loaf's width where it fills an empty area.
const WIDTH: Pixels = px(72.0);
/// The loaf's width beside a label.
const SMALL_WIDTH: Pixels = px(32.0);
/// The loaf's width where an icon would sit.
const ICON_WIDTH: Pixels = px(20.0);
/// How far through the loop the mark has fully risen.
const RISEN_AT: f32 = 0.6;
/// How far through the loop the risen mark starts to fade.
const FADES_FROM: f32 = 0.85;
/// The risen circle's radius at full reach, in half-diagonals of the mark:
/// CSS's `circle(150%)`.
const FULL_REACH: f32 = 1.5;

/// The loading loaf, looping for as long as it is drawn.
#[derive(IntoElement)]
pub struct LoadingLoaf {
    /// Keys the loop's start, so it runs on across frames.
    id: ElementId,
    /// How wide the mark is.
    width: Pixels,
}

impl LoadingLoaf {
    /// The loaf for an empty area, 72px wide; `id` keeps its loop running
    /// across frames.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            width: WIDTH,
        }
    }

    /// Draws it 32px wide, to sit beside a label.
    #[must_use]
    pub const fn small(mut self) -> Self {
        self.width = SMALL_WIDTH;
        self
    }

    /// Draws it 20px wide, to sit where a row's icon does.
    #[must_use]
    pub const fn icon(mut self) -> Self {
        self.width = ICON_WIDTH;
        self
    }
}

/// How the full-colour mark draws at one moment of the loop.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Proof {
    /// How far the circle has risen, 0 to 1.
    reach: f32,
    /// How solid the risen mark is, 0 to 1.
    opacity: f32,
}

impl Proof {
    /// The whole mark in full colour.
    const RISEN: Self = Self {
        reach: 1.0,
        opacity: 1.0,
    };

    /// The loop `elapsed` after it started: rising on `ease-rise` until
    /// [`RISEN_AT`], holding until [`FADES_FROM`], then fading out. Under
    /// `reduce_motion` it is risen throughout.
    fn at(elapsed: Duration, reduce_motion: bool) -> Self {
        if reduce_motion {
            return Self::RISEN;
        }
        let progress = loop_progress(elapsed);
        if progress < RISEN_AT {
            Self {
                reach: Curve::Rise.ease(progress / RISEN_AT),
                opacity: 1.0,
            }
        } else if progress < FADES_FROM {
            Self::RISEN
        } else {
            Self {
                reach: 1.0,
                opacity: 1.0 - Curve::Rise.ease((progress - FADES_FROM) / (1.0 - FADES_FROM)),
            }
        }
    }
}

/// How far through its current loop the loaf is `elapsed` after it
/// started, 0 to 1. Whole milliseconds, so it stays exact however long
/// the loaf has been shown.
fn loop_progress(elapsed: Duration) -> f32 {
    let length = DURATION_PROOF.as_millis();
    let into = elapsed
        .as_millis()
        .checked_rem(length)
        .and_then(|millis| u16::try_from(millis).ok())
        .unwrap_or_default();
    let whole = u16::try_from(length).unwrap_or(u16::MAX);
    f32::from(into) / f32::from(whole)
}

/// The parts of `bounds` inside the circle of `radius` centred on its
/// bottom-right corner, as rows `step` tall from the top down. A circle
/// that covers `bounds` is `bounds` itself.
fn risen_rows(bounds: Bounds<Pixels>, radius: f32, step: f32) -> impl Iterator<Item = Bounds<Pixels>> {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let covered = radius >= width.hypot(height);
    let right = f32::from(bounds.right());
    let bottom = f32::from(bounds.bottom());
    let tops = iter::successors(Some(f32::from(bounds.top())), move |top| Some(top + step))
        .take_while(move |top| !covered && *top < bottom && step > 0.0);
    let rows = tops.filter_map(move |top| {
        let tall = step.min(bottom - top);
        // The circle's half-width where it crosses the row's middle.
        let below = bottom - (top + tall / 2.0);
        (below < radius).then(|| {
            let across = (radius * radius - below * below).sqrt().min(width);
            Bounds::new(point(px(right - across), px(top)), size(px(across), px(tall)))
        })
    });
    covered.then_some(bounds).into_iter().chain(rows)
}

impl RenderOnce for LoadingLoaf {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let started = window.use_keyed_state(self.id, cx, |_, _| Instant::now());
        let reduce = cx.reduce_motion();
        if !reduce {
            window.request_animation_frame();
        }
        let proof = Proof::at(Instant::now().saturating_duration_since(*started.read(cx)), reduce);
        let mark = mark_size(self.width);
        let mark_canvas = canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                paint_mark(bounds, scheme.neutral_soft, scheme.neutral_soft, window, cx);
                let half_diagonal = f32::from(bounds.size.width).hypot(f32::from(bounds.size.height)) / SQRT_2;
                let radius = proof.reach * FULL_REACH * half_diagonal;
                let ink = scheme.ink.opacity(proof.opacity);
                let dot = scheme.accent.opacity(proof.opacity);
                for row in risen_rows(bounds, radius, 1.0 / window.scale_factor()) {
                    window.with_content_mask(Some(ContentMask { bounds: row }), |window| {
                        paint_mark(bounds, ink, dot, window, cx);
                    });
                }
            },
        )
        .size_full();
        div()
            .debug_selector(|| "loading-loaf".into())
            .flex_none()
            .w(mark.width)
            .h(mark.height)
            .child(mark_canvas)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A mark 72 wide and 57 tall with its top left at (10, 20).
    fn mark() -> Bounds<Pixels> {
        Bounds::new(point(px(10.0), px(20.0)), size(px(72.0), px(57.0)))
    }

    /// `part` of one loop.
    fn part(part: f32) -> Duration {
        DURATION_PROOF.mul_f32(part)
    }

    #[test]
    fn the_loop_rises_holds_then_fades() {
        assert_eq!(Proof::at(Duration::ZERO, false).reach, 0.0);
        let rising = Proof::at(part(0.3), false);
        assert!(rising.reach > 0.0 && rising.reach < 1.0, "{rising:?}");
        assert_eq!(rising.opacity, 1.0);
        assert_eq!(Proof::at(part(0.7), false), Proof::RISEN);
        let fading = Proof::at(part(0.95), false);
        assert_eq!(fading.reach, 1.0);
        assert!(fading.opacity < 0.5, "{fading:?}");
    }

    #[test]
    fn a_second_loop_draws_as_the_first() {
        let into = Duration::from_millis(700);
        assert_eq!(
            Proof::at(DURATION_PROOF.saturating_mul(3).saturating_add(into), false),
            Proof::at(into, false)
        );
    }

    #[test]
    fn reduced_motion_holds_the_loaf_still() {
        for elapsed in [Duration::ZERO, part(0.3), part(0.95), DURATION_PROOF] {
            assert_eq!(Proof::at(elapsed, true), Proof::RISEN);
        }
    }

    #[test]
    fn the_circle_rises_from_the_bottom_right_corner() {
        let rows: Vec<Bounds<Pixels>> = risen_rows(mark(), 10.0, 1.0).collect();
        assert_eq!(rows.len(), 10);
        for row in &rows {
            assert_eq!(row.right(), mark().right());
            assert!(row.top() >= mark().bottom() - px(10.0), "{row:?}");
            assert!(row.size.width <= px(10.0), "{row:?}");
        }
        let widths: Vec<Pixels> = rows.iter().map(|row| row.size.width).collect();
        assert!(widths.is_sorted(), "wider toward the bottom: {widths:?}");
    }

    #[test]
    fn rows_stay_inside_the_mark() {
        for row in risen_rows(mark(), 80.0, 0.5) {
            assert!(row.left() >= mark().left() && row.top() >= mark().top(), "{row:?}");
            assert!(
                row.right() <= mark().right() && row.bottom() <= mark().bottom(),
                "{row:?}"
            );
        }
    }

    #[test]
    fn a_circle_past_the_far_corner_covers_the_mark() {
        assert_eq!(risen_rows(mark(), 92.0, 1.0).collect::<Vec<_>>(), [mark()]);
        assert_eq!(risen_rows(mark(), 0.0, 1.0).count(), 0);
    }
}
