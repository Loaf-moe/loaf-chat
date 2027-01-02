//! macOS: an unpainted band that moves the window under the traffic lights.

use gpui::{
    App, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent, ParentElement as _, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::{HEIGHT, SELECTOR, WindowChrome, trailing_control};
use crate::ui::theme::SPACE_2;

/// Whether a press in the band is waiting to become a move.
struct Press {
    /// Set by a press, cleared when the move starts or the button lifts.
    armed: bool,
}

impl RenderOnce for WindowChrome {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let press = window.use_state(cx, |_, _| Press { armed: false });
        div()
            .id("window-chrome")
            .debug_selector(|| SELECTOR.to_owned())
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .justify_end()
            .pr(SPACE_2)
            .children(self.trailing.map(trailing_control))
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
