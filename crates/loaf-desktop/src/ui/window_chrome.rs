//! The window's own chrome, where the system draws no title bar: on macOS a
//! band that moves the window under the traffic lights; on Linux and
//! Windows gpui-component's title bar, unpainted, with the window buttons.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod title_bar;
#[cfg(target_os = "windows")]
mod windows;

use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, RenderOnce,
    Styled as _, Window, div, px,
};

#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::ui::theme::SPACE_2;

/// Tests set the desktop rather than read this machine's.
#[cfg(all(test, target_os = "linux"))]
pub use linux::Desktop;

/// How tall the chrome is, and the title bar row under it.
pub const HEIGHT: Pixels = px(44.0);

/// What tests find the chrome by.
pub const SELECTOR: &str = "window chrome";

/// The chrome across the top of the window. On macOS an unpainted band: a
/// press that then moves hands the window to the system's own drag, and a
/// double-click does what System Settings says a title bar's does. On Linux,
/// gpui-component's title bar without its paint, which moves, maximises and
/// closes the window; drawn only where the compositor and desktop draw none.
/// On Windows the same title bar, on every window that isn't fullscreen.
/// A control it is given sits at its trailing end on every platform, with
/// or without a title bar.
#[derive(IntoElement, Default)]
pub struct WindowChrome {
    /// The control at its trailing end.
    trailing: Option<AnyElement>,
}

impl WindowChrome {
    /// Puts `control` at the chrome's trailing end: `space-2` in from the
    /// window's edge, or before the window buttons where Loaf draws them.
    #[must_use]
    pub fn trailing(mut self, control: impl IntoElement) -> Self {
        self.trailing = Some(control.into_any_element());
        self
    }
}

/// `control` as it sits in the chrome: a press on it is its own, and never
/// starts moving the window.
fn trailing_control(control: AnyElement) -> Div {
    div()
        .debug_selector(|| "window chrome trailing".to_owned())
        .flex_none()
        .flex()
        .items_center()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(control)
}

/// The chrome's trailing control at the end of a band across the top of the
/// window, `space-2` in from its edge; the band itself takes no clicks.
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn trailing_alone(control: AnyElement) -> Div {
    div()
        .absolute()
        .top_0()
        .right_0()
        .h(HEIGHT)
        .flex()
        .items_center()
        .pr(SPACE_2)
        .child(trailing_control(control))
}

/// The row across the top of a layout that the chrome sits over: as tall as
/// the chrome, and empty.
#[derive(IntoElement, Default)]
pub struct TitleBarRow;

impl RenderOnce for TitleBarRow {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .debug_selector(|| "title-bar-row".to_owned())
            .flex_none()
            .w_full()
            .h(HEIGHT)
    }
}
