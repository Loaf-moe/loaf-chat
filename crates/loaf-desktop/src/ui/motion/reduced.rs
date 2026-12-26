//! The system's reduced-motion setting on macOS, read into GPUI's, which
//! every [`Transition`](super::Transition) honours. gpui-component reads it
//! once at start; this reads it again each time the window becomes active,
//! since changing it means visiting the system's settings, which takes focus
//! away. On Linux gpui-component follows the settings portal itself.

use gpui::{App, Context, Window};

/// Reads the system's reduced-motion setting into the app now, and again
/// whenever `window` becomes active, for as long as `cx`'s view lives.
pub fn follow_reduced_motion<V>(window: &mut Window, cx: &mut Context<V>)
where
    V: 'static,
{
    read(cx);
    cx.observe_window_activation(window, |_, window, cx| {
        if window.is_window_active() {
            read(cx);
        }
    })
    .detach();
}

/// Sets the app's reduced motion to the system's.
fn read(cx: &mut App) {
    cx.set_reduce_motion(system_reduces_motion());
}

/// Whether "Reduce motion" is on in the Accessibility settings.
fn system_reduces_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(test)]
mod unit_tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn reading_takes_the_system_setting(cx: &mut TestAppContext) {
        let system = system_reduces_motion();
        cx.update(|cx| {
            cx.set_reduce_motion(!system);
            read(cx);
            assert_eq!(cx.reduce_motion(), system);
        });
    }
}
