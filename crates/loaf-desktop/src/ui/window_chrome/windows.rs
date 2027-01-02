//! Windows: gpui-component's title bar with the window buttons, on every
//! window that isn't fullscreen.

use gpui::{App, Empty, IntoElement, RenderOnce, Window};

use super::title_bar::TitleBar;
use super::{WindowChrome, trailing_alone};

impl RenderOnce for WindowChrome {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        match (window.is_fullscreen(), self.trailing) {
            (false, trailing) => TitleBar::new(trailing).into_any_element(),
            (true, Some(control)) => trailing_alone(control).into_any_element(),
            (true, None) => Empty.into_any_element(),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{
        InteractiveElement as _, IntoElement, Modifiers, ParentElement as _, Render, StatefulInteractiveElement as _,
        Styled as _, TestAppContext, WindowAppearance, div, px,
    };

    use super::super::{HEIGHT, SELECTOR, WindowChrome};
    use crate::test_support::{bounds, themed_window};
    use crate::ui::theme::SPACE_2;

    /// A page whose chrome holds a control that counts its clicks.
    #[derive(Default)]
    struct WithControl {
        /// How many times the control was clicked.
        clicks: usize,
    }

    impl Render for WithControl {
        fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let control = div()
                .id("control")
                .debug_selector(|| "control".to_owned())
                .size(px(32.0))
                .on_click(cx.listener(|this, _, _, _| this.clicks = this.clicks.saturating_add(1)));
            div()
                .relative()
                .size_full()
                .child(WindowChrome::default().trailing(control))
        }
    }

    #[gpui::test]
    fn a_window_draws_the_chrome(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| WithControl::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds(SELECTOR).is_some());
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn in_the_title_bar_the_trailing_control_takes_its_clicks(cx: &mut TestAppContext) {
        let (page, cx) = themed_window(cx, WindowAppearance::Light, |_, _| WithControl::default());
        cx.run_until_parked();
        let control = bounds(cx, "control");
        let window = cx.update(|window, _| window.viewport_size());
        // The window buttons come after it.
        assert!(control.right() <= window.width - SPACE_2);
        assert!(control.bottom() <= px(HEIGHT));
        cx.simulate_click(control.center(), Modifiers::none());
        assert_eq!(page.read_with(cx, |page, _| page.clicks), 1);
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn a_fullscreen_window_draws_the_trailing_control_alone(cx: &mut TestAppContext) {
        let (page, cx) = themed_window(cx, WindowAppearance::Light, |_, _| WithControl::default());
        cx.update(|window, _| window.toggle_fullscreen());
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds(SELECTOR).is_none());
        let control = bounds(cx, "control");
        let window = cx.update(|window, _| window.viewport_size());
        assert_eq!(control.right(), window.width - SPACE_2);
        cx.simulate_click(control.center(), Modifiers::none());
        assert_eq!(page.read_with(cx, |page, _| page.clicks), 1);
    }
}
