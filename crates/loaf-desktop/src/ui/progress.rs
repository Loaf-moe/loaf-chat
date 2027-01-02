//! The design system's Progress: how far a job of known size is, as
//! gpui-component's progress bar at the design system's height and colours.

use gpui::{App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, px};
use gpui_component::progress::Progress as Bar;
use gpui_component::{Sizable as _, Size};

use crate::ui::theme::Scheme;

/// How tall the bar is; gpui-component rounds it fully at half of it.
const HEIGHT: f32 = 6.0;
/// The share of a whole job, in hundredths of a percent.
const WHOLE: u64 = 10_000;

/// A bar filled to `arrived` of `expected`.
#[derive(IntoElement)]
pub struct Progress {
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
        Self { arrived, expected }
    }

    /// The share done, in hundredths of a percent, from 0 to 10,000.
    fn share(&self) -> u16 {
        u64::from(self.arrived.min(self.expected))
            .checked_mul(WHOLE)
            .and_then(|done| done.checked_div(u64::from(self.expected)))
            .and_then(|share| u16::try_from(share).ok())
            .unwrap_or(0)
    }

    /// The share done as the percentage gpui-component's bar takes.
    #[expect(clippy::float_arithmetic, reason = "the bar takes its value as a float percentage")]
    fn percent(&self) -> f32 {
        f32::from(self.share()) / 100.0
    }
}

impl RenderOnce for Progress {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let percent = self.share().checked_div(100).unwrap_or(0);
        div()
            .debug_selector(move || format!("progress {percent}"))
            .w_full()
            .child(
                Bar::new("progress")
                    .value(self.percent())
                    .color(scheme.ink)
                    .with_size(Size::Size(px(HEIGHT))),
            )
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
        let bar = Progress::new(130, 310);
        let track = 310.0_f32;
        let fill = track * bar.percent() / 100.0;
        assert!((fill - 130.0).abs() < 1.0, "{fill}");
        let cx = open(cx, 130, 310);
        let drawn = cx.debug_bounds("progress 41").unwrap();
        assert_eq!(drawn.size.width, px(track));
    }

    #[gpui::test]
    fn nothing_expected_is_an_empty_bar(cx: &mut TestAppContext) {
        assert_eq!(Progress::new(0, 0).share(), 0);
        assert_eq!(Progress::new(5, 0).share(), 0);
        assert_eq!(Progress::new(400, 310).share(), 10_000);
        let cx = open(cx, 0, 0);
        assert!(cx.debug_bounds("progress 0").is_some());
    }
}
