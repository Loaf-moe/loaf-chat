//! The system's reduced-motion setting on macOS. gpui-component reads it
//! once at start; this has it read again each time the window becomes
//! active, since changing it means visiting the system's settings, which
//! takes focus away. A motion picked in Loaf's settings takes the flag over,
//! and gpui-component's readings then leave it alone.

use gpui::{Context, Window};
use gpui_base::apply_system_reduce_motion;

/// Has the system's reduced-motion setting read again whenever `window`
/// becomes active, for as long as `cx`'s view lives.
pub fn follow_reduced_motion<V>(window: &mut Window, cx: &mut Context<V>)
where
    V: 'static,
{
    cx.observe_window_activation(window, |_, window, cx| {
        if window.is_window_active() {
            apply_system_reduce_motion(cx);
        }
    })
    .detach();
}
