//! Quitting: closing the app's one window quits, and so does the quit
//! shortcut (⌘Q on macOS, Ctrl+Q elsewhere) or the app menu. Each leaves
//! the call first.

use alloc::rc::Rc;

use gpui::{App, KeyBinding, Menu, MenuItem, QuitMode, actions};

use crate::bridge::Bridge;
use crate::identity::APP_NAME;
use crate::messages;

actions!(loaf, [Quit]);

/// The quit shortcut. (GPUI's `secondary-` modifier needs the host OS passed
/// in, which `KeyBinding::new` doesn't do, so each OS names its own.)
#[cfg(target_os = "macos")]
pub const QUIT_KEYSTROKE: &str = "cmd-q";
/// The quit shortcut.
#[cfg(not(target_os = "macos"))]
pub const QUIT_KEYSTROKE: &str = "ctrl-q";

/// Quits through `quit`, once any call is left, when the last window closes
/// or on ⌘Q / Ctrl+Q, and gives the app its menu. The app passes
/// `App::quit`; tests pass a recorder.
pub fn install(cx: &mut App, quit: impl Fn(&mut App) + 'static) {
    let quit: Rc<dyn Fn(&mut App)> = Rc::new(quit);
    let on_close = Rc::clone(&quit);
    // On Linux gpui's default quits as soon as the last window closes,
    // which would cut the leave short.
    cx.set_quit_mode(QuitMode::Explicit);
    cx.on_window_closed(move |cx, _| {
        if cx.windows().is_empty() {
            leave_call_and_quit(Rc::clone(&on_close), cx);
        }
    })
    .detach();
    cx.on_action(move |_: &Quit, cx| leave_call_and_quit(Rc::clone(&quit), cx));
    cx.bind_keys([KeyBinding::new(QUIT_KEYSTROKE, Quit, None)]);
    cx.set_menus([Menu::new(APP_NAME).items([MenuItem::action(messages::quit_item(APP_NAME), Quit)])]);
}

/// Leaves the call, if any, and runs `quit` once the homeserver has
/// answered the leave or matrix-sdk has given up reaching it.
fn leave_call_and_quit(quit: Rc<dyn Fn(&mut App)>, cx: &mut App) {
    leave_call_then(cx, move |cx| quit(cx));
}

/// Leaves the call, if any, and runs `then` once the homeserver has
/// answered the leave or matrix-sdk has given up reaching it.
pub fn leave_call_then(cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    // There is no bridge while the core is starting or couldn't start.
    let left = cx.try_global::<Bridge>().map(Bridge::leave_call);
    cx.spawn(async move |cx| {
        if let Some(left) = left {
            left.await;
        }
        cx.update(then);
    })
    .detach();
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{TestAppContext, WindowAppearance};

    use super::{QUIT_KEYSTROKE, install};
    use crate::test_support::themed_window;

    struct Empty;

    impl gpui::Render for Empty {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    #[gpui::test]
    fn closing_the_window_quits(cx: &mut TestAppContext) {
        let quit = Rc::new(Cell::new(false));
        let flag = Rc::clone(&quit);
        cx.update(|cx| install(cx, move |_| flag.set(true)));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Empty);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        assert!(quit.get());
    }

    #[gpui::test]
    fn the_quit_shortcut_quits(cx: &mut TestAppContext) {
        let quit = Rc::new(Cell::new(false));
        let flag = Rc::clone(&quit);
        cx.update(|cx| install(cx, move |_| flag.set(true)));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Empty);
        cx.simulate_keystrokes(QUIT_KEYSTROKE);
        assert!(quit.get());
    }
}
