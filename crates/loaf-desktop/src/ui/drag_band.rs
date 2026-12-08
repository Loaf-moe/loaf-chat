//! The band across the top of the window that moves it, where the title bar
//! was.

use gpui::{
    App, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

/// How tall the band is.
const HEIGHT: f32 = 44.0;

/// What tests find the band by.
#[cfg(test)]
pub const SELECTOR: &str = "drag band";

/// An unpainted band over the top of the window. A press that then moves
/// hands the window to the system's own drag; a double-click does what System
/// Settings says a title bar's does.
#[derive(IntoElement, Default)]
pub struct DragBand;

/// Whether a press in the band is waiting to become a move.
struct Press {
    /// Set by a press, cleared when the move starts or the button lifts.
    armed: bool,
}

impl RenderOnce for DragBand {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let press = window.use_state(cx, |_, _| Press { armed: false });
        div()
            .id("drag-band")
            .debug_selector(|| "drag band".to_owned())
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(HEIGHT))
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(&press, |press, _, _, _| press.armed = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                window.listener_for(&press, |press, _, _, _| press.armed = false),
            )
            .on_mouse_down_out(window.listener_for(&press, |press, _, _, _| press.armed = false))
            .on_mouse_move(window.listener_for(&press, |press, event: &MouseMoveEvent, window, _| {
                if press.armed && event.pressed_button == Some(MouseButton::Left) {
                    window.start_window_move();
                }
                press.armed = false;
            }))
    }
}
