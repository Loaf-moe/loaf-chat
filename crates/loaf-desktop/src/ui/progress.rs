//! The design system's Progress: how far a job is. A job of known size is
//! gpui-component's progress bar at the design system's height and colours.
//! A job whose size can't be known is the indeterminate bar: a fill a third
//! of the track wide that crosses it once every `duration-proof`.

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Styled as _, Window, div, px, relative,
};
use gpui_component::progress::Progress as Bar;
use gpui_component::{Sizable as _, Size};

use crate::ui::motion::DURATION_PROOF;
use crate::ui::theme::Scheme;

/// How tall the bar is; gpui-component rounds it fully at half of it.
const HEIGHT: f32 = 6.0;
/// The share of a whole job, in hundredths of a percent.
const WHOLE: u64 = 10_000;
/// How much of the track the indeterminate fill covers.
const SLIDE_WIDTH: f32 = 1.0 / 3.0;
/// How solid the indeterminate bar's track is.
const TRACK_OPACITY: f32 = 0.16;

/// A progress bar.
#[derive(IntoElement)]
pub struct Progress(Amount);

/// What a bar knows of its job.
enum Amount {
    /// The job says how much is done.
    Known(Share),
    /// The job reports no progress.
    Unknown,
}

/// How much of a job is done.
struct Share {
    /// How much is done.
    arrived: u32,
    /// How much there is; 0 is an empty bar.
    expected: u32,
}

impl Progress {
    /// A bar at `arrived` of `expected`; 0 of 0 is empty, and more than
    /// expected is full.
    #[must_use]
    pub const fn new(arrived: u32, expected: u32) -> Self {
        Self(Amount::Known(Share { arrived, expected }))
    }

    /// The bar for a job that reports no progress.
    #[must_use]
    pub const fn indeterminate() -> Self {
        Self(Amount::Unknown)
    }
}

impl Share {
    /// The share done, in hundredths of a percent, from 0 to 10,000.
    fn hundredths(&self) -> u16 {
        u64::from(self.arrived.min(self.expected))
            .checked_mul(WHOLE)
            .and_then(|done| done.checked_div(u64::from(self.expected)))
            .and_then(|share| u16::try_from(share).ok())
            .unwrap_or(0)
    }

    /// The share done as the percentage gpui-component's bar takes.
    #[expect(clippy::float_arithmetic, reason = "the bar takes its value as a float percentage")]
    fn percent(&self) -> f32 {
        f32::from(self.hundredths()) / 100.0
    }

    /// The bar filled to this share.
    fn draw(&self, scheme: &Scheme) -> AnyElement {
        let percent = self.hundredths().checked_div(100).unwrap_or(0);
        div()
            .debug_selector(move || format!("progress {percent}"))
            .w_full()
            .child(
                Bar::new("progress")
                    .value(self.percent())
                    .color(scheme.ink)
                    .with_size(Size::Size(px(HEIGHT))),
            )
            .into_any_element()
    }
}

/// Where the indeterminate fill sits at one moment, as shares of the
/// track from its left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Slide {
    /// The fill's left edge.
    start: f32,
    /// The fill's right edge.
    end: f32,
}

impl Slide {
    /// The fill halfway across, where it holds under reduced motion.
    const MIDDLE: f32 = 0.5;

    /// The fill `progress` of the way through one pass, 0 to 1: it enters
    /// at the left edge, crosses at a steady speed and leaves at the right.
    #[expect(clippy::float_arithmetic, reason = "the fill's place is a share of the track")]
    fn at(progress: f32) -> Self {
        let left = progress.mul_add(1.0 + SLIDE_WIDTH, -SLIDE_WIDTH);
        Self {
            start: left.clamp(0.0, 1.0),
            end: (left + SLIDE_WIDTH).clamp(0.0, 1.0),
        }
    }

    /// `fill` placed here on its track.
    #[expect(clippy::float_arithmetic, reason = "the fill's width is a share of the track")]
    fn place(self, fill: Div) -> Div {
        fill.left(relative(self.start)).w(relative(self.end - self.start))
    }
}

/// The indeterminate bar: its fill crosses the track for as long as it is
/// drawn, and holds in the middle under `reduce_motion`.
fn draw_indeterminate(scheme: &Scheme, reduce_motion: bool) -> AnyElement {
    let fill = div().absolute().top_0().h_full().rounded_full().bg(scheme.ink);
    let fill = if reduce_motion {
        Slide::at(Slide::MIDDLE)
            .place(fill)
            .debug_selector(|| "progress fill".into())
            .into_any_element()
    } else {
        fill.debug_selector(|| "progress fill".into())
            .with_animation(
                "progress-slide",
                Animation::new(DURATION_PROOF).repeat(),
                |fill, progress| Slide::at(progress).place(fill),
            )
            .into_any_element()
    };
    div()
        .debug_selector(|| "progress indeterminate".into())
        .relative()
        .w_full()
        .h(px(HEIGHT))
        .rounded_full()
        .bg(scheme.ink.opacity(TRACK_OPACITY))
        .child(fill)
        .into_any_element()
}

impl RenderOnce for Progress {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = cx.global::<Scheme>();
        match self.0 {
            Amount::Known(share) => share.draw(scheme),
            Amount::Unknown => draw_indeterminate(scheme, cx.reduce_motion()),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;

    use crate::test_support::themed_window;

    /// A bar at a fixed share, in a 310px column.
    struct Bars(u32, u32);

    impl Render for Bars {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w(px(310.0)).child(Progress::new(self.0, self.1))
        }
    }

    /// Opens a bar at `arrived` of `expected`, in light.
    fn open(cx: &mut TestAppContext, arrived: u32, expected: u32) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, move |_, _| Bars(arrived, expected));
        cx.run_until_parked();
        cx
    }

    #[gpui::test]
    #[expect(clippy::float_arithmetic, reason = "the share is checked within a pixel")]
    fn the_bar_fills_its_share(cx: &mut TestAppContext) {
        let bar = Share {
            arrived: 130,
            expected: 310,
        };
        let track = 310.0_f32;
        let fill = track * bar.percent() / 100.0;
        assert!((fill - 130.0).abs() < 1.0, "{fill}");
        let cx = open(cx, 130, 310);
        let drawn = cx.debug_bounds("progress 41").unwrap();
        assert_eq!(drawn.size.width, px(track));
    }

    #[test]
    fn the_indeterminate_fill_crosses_the_track_a_third_wide() {
        // It enters at the left edge, is whole a quarter of the way in,
        // sits in the middle halfway, and leaves at the right edge.
        assert_eq!(Slide::at(0.0), Slide { start: 0.0, end: 0.0 });
        let whole = Slide::at(0.25);
        assert!(
            whole.start.abs() < 0.001 && (whole.end - 1.0 / 3.0).abs() < 0.001,
            "{whole:?}"
        );
        let middle = Slide::at(0.5);
        assert!(
            (middle.start - 1.0 / 3.0).abs() < 0.001 && (middle.end - 2.0 / 3.0).abs() < 0.001,
            "{middle:?}"
        );
        let leaving = Slide::at(0.875);
        assert!(
            (leaving.start - 5.0 / 6.0).abs() < 0.001 && (leaving.end - 1.0).abs() < 0.001,
            "{leaving:?}"
        );
        assert_eq!(Slide::at(1.0), Slide { start: 1.0, end: 1.0 });
    }

    /// An indeterminate bar in a 310px column.
    struct Sliding;

    impl Render for Sliding {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w(px(310.0)).child(Progress::indeterminate())
        }
    }

    #[gpui::test]
    #[expect(clippy::float_arithmetic, reason = "the fill is checked within a pixel")]
    fn under_reduced_motion_the_indeterminate_fill_holds_in_the_middle(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Sliding);
        cx.run_until_parked();
        let track = cx.debug_bounds("progress indeterminate").unwrap();
        let fill = cx.debug_bounds("progress fill").unwrap();
        assert_eq!(track.size, gpui::size(px(310.0), px(6.0)));
        assert!((f32::from(fill.size.width) - 310.0 / 3.0).abs() < 1.0, "{fill:?}");
        assert!(
            (f32::from(fill.left()) - f32::from(track.left()) - 310.0 / 3.0).abs() < 1.0,
            "{fill:?}"
        );
    }

    #[gpui::test]
    fn nothing_expected_is_an_empty_bar(cx: &mut TestAppContext) {
        let share = |arrived, expected| Share { arrived, expected }.hundredths();
        assert_eq!(share(0, 0), 0);
        assert_eq!(share(5, 0), 0);
        assert_eq!(share(400, 310), 10_000);
        let cx = open(cx, 0, 0);
        assert!(cx.debug_bounds("progress 0").is_some());
    }
}
