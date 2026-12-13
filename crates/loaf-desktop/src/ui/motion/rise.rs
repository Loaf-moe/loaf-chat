//! The rise: a fill that grows as a circle from a shape's bottom-right
//! corner, clipped to the shape's rounded outline. GPUI clips only to
//! rectangles, so the clipped circle is drawn as one polygon.

use core::f32::consts::{FRAC_PI_2, PI};
use core::mem::take;

use gpui::{
    App, Bounds, Hsla, IntoElement, ParentElement as _, PathBuilder, Pixels, Point, RenderOnce, Styled as _, Window,
    canvas, div, fill, point, px, size,
};

use super::{Curve, DURATION_BASE, DURATION_RISE, Timing};

/// Segments in the circle's polygon.
const CIRCLE_SEGMENTS: u16 = 48;
/// Segments in each rounded corner's arc.
const CORNER_SEGMENTS: u16 = 8;
/// How much the circle's polygon overreaches its radius, so at full coverage
/// the flat segments still clear the far corner.
const OVERREACH: f32 = 1.02;

/// The rise's timings: rising over `duration-rise` on `ease-rise`, sinking
/// over `duration-base` on `ease-in`.
#[must_use]
pub const fn rise_timings() -> (Timing, Timing) {
    (
        Timing::new(DURATION_RISE, Curve::Rise),
        Timing::new(DURATION_BASE, Curve::In),
    )
}

/// A point in pixels, as plain numbers for the geometry.
type Spot = (f32, f32);

/// `spot` as a GPUI point.
fn to_point((x, y): Spot) -> Point<Pixels> {
    point(px(x), px(y))
}

/// The rounded rectangle `bounds` with corners of `radius`, as a polygon
/// running clockwise on screen.
fn rounded_outline(bounds: Bounds<Pixels>, radius: Pixels) -> Vec<Spot> {
    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let radius = f32::from(radius).clamp(0.0, width.min(height) / 2.0);
    // Each corner's centre, and the angle its arc starts at (y grows down).
    let corners = [
        (left + width - radius, top + radius, -FRAC_PI_2),
        (left + width - radius, top + height - radius, 0.0),
        (left + radius, top + height - radius, FRAC_PI_2),
        (left + radius, top + radius, PI),
    ];
    corners
        .into_iter()
        .flat_map(|(centre_x, centre_y, start)| {
            (0..=CORNER_SEGMENTS).map(move |step| {
                let angle = start + FRAC_PI_2 * f32::from(step) / f32::from(CORNER_SEGMENTS);
                (centre_x + radius * angle.cos(), centre_y + radius * angle.sin())
            })
        })
        .collect()
}

/// The circle centred on `centre` with `radius`, as a polygon running
/// clockwise on screen.
fn circle((x, y): Spot, radius: f32) -> Vec<Spot> {
    (0..CIRCLE_SEGMENTS)
        .map(|step| {
            let angle = 2.0 * PI * f32::from(step) / f32::from(CIRCLE_SEGMENTS);
            (x + radius * angle.cos(), y + radius * angle.sin())
        })
        .collect()
}

/// Which side of the line from `from` to `to` the spot `at` lies on:
/// positive on the inside of a clockwise (on screen) polygon.
fn side(from: Spot, to: Spot, at: Spot) -> f32 {
    (to.0 - from.0) * (at.1 - from.1) - (to.1 - from.1) * (at.0 - from.0)
}

/// Where the segment from `start` to `end` crosses the line from `from` to `to`.
fn crossing(start: Spot, end: Spot, from: Spot, to: Spot) -> Spot {
    let before = side(from, to, start);
    let after = side(from, to, end);
    let share = before / (before - after);
    (start.0 + share * (end.0 - start.0), start.1 + share * (end.1 - start.1))
}

/// `subject` clipped to the convex, clockwise polygon `clip`
/// (Sutherland–Hodgman).
fn clip_to(subject: Vec<Spot>, clip: &[Spot]) -> Vec<Spot> {
    let mut kept = subject;
    for (&from, &to) in clip.iter().zip(clip.iter().cycle().skip(1)) {
        let input = take(&mut kept);
        let Some(&last) = input.last() else {
            return kept;
        };
        let mut previous = last;
        for current in input {
            let current_in = side(from, to, current) >= 0.0;
            let previous_in = side(from, to, previous) >= 0.0;
            if current_in != previous_in {
                kept.push(crossing(previous, current, from, to));
            }
            if current_in {
                kept.push(current);
            }
            previous = current;
        }
    }
    kept
}

/// The risen fill of the rounded rectangle `bounds` (corners of `radius`)
/// at `coverage` (0 to 1), as a polygon: a circle from the bottom-right
/// corner, reaching the top-left corner at full coverage, clipped to the
/// rounded outline. Empty at no coverage.
#[must_use]
pub fn rise_outline(bounds: Bounds<Pixels>, radius: Pixels, coverage: f32) -> Vec<Point<Pixels>> {
    if coverage <= 0.0 {
        return Vec::new();
    }
    let outline = rounded_outline(bounds, radius);
    let risen = if coverage >= 1.0 {
        outline
    } else {
        let diagonal = f32::from(bounds.size.width).hypot(f32::from(bounds.size.height));
        let corner = bounds.bottom_right();
        let centre = (f32::from(corner.x), f32::from(corner.y));
        clip_to(circle(centre, coverage * diagonal * OVERREACH), &outline)
    };
    risen.into_iter().map(to_point).collect()
}

/// The rise drawn behind a control's content: `from` filling the shape, with
/// `to` risen over it to `coverage`. It fills its parent, which must be
/// positioned. Under reduced motion `to` fades in over `from` instead.
#[derive(IntoElement)]
pub struct RiseFill {
    /// The resting fill.
    from: Hsla,
    /// The risen fill.
    to: Hsla,
    /// How far `to` has risen, 0 to 1.
    coverage: f32,
    /// The shape's corner radius.
    radius: Pixels,
    /// How far the painted shape is drawn in toward its centre, 0 to 1: a
    /// press insets a button's fill to 0.985 of its size.
    inset: f32,
}

impl RiseFill {
    /// `to` risen over `from` to `coverage`, in a shape with corners of `radius`.
    #[must_use]
    pub const fn new(from: Hsla, to: Hsla, coverage: f32, radius: Pixels) -> Self {
        Self {
            from,
            to,
            coverage,
            radius,
            inset: 0.0,
        }
    }

    /// Draws the shape `inset` (0 to 1) of its size in toward its centre.
    #[must_use]
    pub const fn inset(mut self, inset: f32) -> Self {
        self.inset = inset;
        self
    }
}

/// `bounds` scaled about its centre to `scale` of its size.
fn scaled(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let width = f32::from(bounds.size.width) * scale;
    let height = f32::from(bounds.size.height) * scale;
    let centre = bounds.center();
    Bounds::new(
        to_point((f32::from(centre.x) - width / 2.0, f32::from(centre.y) - height / 2.0)),
        size(px(width), px(height)),
    )
}

impl RenderOnce for RiseFill {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Self {
            from,
            to,
            coverage,
            radius,
            inset,
        } = self;
        div().absolute().inset_0().child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, cx| {
                    let scale = 1.0 - inset.clamp(0.0, 1.0);
                    let shape = scaled(bounds, scale);
                    let radius = px(f32::from(radius).min(f32::from(shape.size.height) / 2.0) * scale);
                    window.paint_quad(fill(shape, from).corner_radii(radius));
                    if cx.reduce_motion() {
                        let faded = to.opacity(coverage.clamp(0.0, 1.0));
                        window.paint_quad(fill(shape, faded).corner_radii(radius));
                        return;
                    }
                    let outline = rise_outline(shape, radius, coverage);
                    let mut path = PathBuilder::fill();
                    let mut points = outline.into_iter();
                    let Some(first) = points.next() else {
                        return;
                    };
                    path.move_to(first);
                    for next in points {
                        path.line_to(next);
                    }
                    path.close();
                    match path.build() {
                        Ok(path) => window.paint_path(path, to),
                        Err(error) => tracing::debug!(%error, "couldn't build the rise"),
                    }
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
#[expect(clippy::float_arithmetic, reason = "geometry is checked within a tolerance")]
mod unit_tests {
    use core::f32::consts::PI;

    use gpui::{Bounds, Pixels, Point, point, px, size};

    use super::*;

    /// A 120 × 40 control with 12px corners, away from the origin.
    fn control() -> (Bounds<Pixels>, Pixels) {
        (
            Bounds::new(point(px(30.0), px(50.0)), size(px(120.0), px(40.0))),
            px(12.0),
        )
    }

    /// The polygon's area, by the shoelace formula.
    fn area(points: &[Point<Pixels>]) -> f32 {
        let mut twice = 0.0;
        for (here, next) in points.iter().zip(points.iter().cycle().skip(1)) {
            twice += f32::from(here.x) * f32::from(next.y) - f32::from(next.x) * f32::from(here.y);
        }
        (twice / 2.0).abs()
    }

    /// Whether `at` is inside the polygon, by ray casting.
    fn contains(points: &[Point<Pixels>], at: Point<Pixels>) -> bool {
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let mut inside = false;
        for (here, next) in points.iter().zip(points.iter().cycle().skip(1)) {
            let (x1, y1, x2, y2) = (
                f32::from(here.x),
                f32::from(here.y),
                f32::from(next.x),
                f32::from(next.y),
            );
            if (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1 {
                inside = !inside;
            }
        }
        inside
    }

    /// Whether `at` lies within the rounded rectangle, give or take `slack`.
    fn within_rounded(bounds: Bounds<Pixels>, radius: Pixels, at: Point<Pixels>, slack: f32) -> bool {
        let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let (right, bottom) = (left + f32::from(bounds.size.width), top + f32::from(bounds.size.height));
        let corner = f32::from(radius);
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let nearest_x = x.clamp(left + corner, right - corner);
        let nearest_y = y.clamp(top + corner, bottom - corner);
        let distance = ((x - nearest_x).powi(2) + (y - nearest_y).powi(2)).sqrt();
        distance <= corner + slack
    }

    #[test]
    fn empty_coverage_is_empty() {
        let (bounds, radius) = control();
        assert_eq!(rise_outline(bounds, radius, 0.0), Vec::new());
    }

    #[test]
    fn full_coverage_is_the_outline() {
        let (bounds, radius) = control();
        let outline = rise_outline(bounds, radius, 1.0);
        let corner = f32::from(radius);
        let rounded = 120.0 * 40.0 - (4.0 - PI) * corner * corner;
        assert!(
            (area(&outline) - rounded).abs() / rounded < 0.01,
            "{} vs {rounded}",
            area(&outline)
        );
        assert!(
            contains(&outline, point(px(33.0), px(53.0 + 10.0))),
            "the top-left edge is covered"
        );
    }

    #[test]
    fn half_coverage_starts_at_the_bottom_right() {
        let (bounds, radius) = control();
        let outline = rise_outline(bounds, radius, 0.5);
        assert!(contains(&outline, point(px(150.0 - 6.0), px(90.0 - 6.0))));
        assert!(!contains(&outline, point(px(30.0 + 6.0), px(50.0 + 6.0))));
    }

    #[test]
    fn nothing_leaves_the_rounded_corners() {
        let (bounds, radius) = control();
        for coverage in [0.3, 0.7, 1.0] {
            for at in rise_outline(bounds, radius, coverage) {
                assert!(within_rounded(bounds, radius, at, 0.5), "{at:?} at {coverage}");
            }
        }
    }
}
