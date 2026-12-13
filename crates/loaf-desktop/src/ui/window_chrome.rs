//! The window's own chrome, where the system draws no title bar: on macOS a
//! band that moves the window under the traffic lights; on Linux
//! gpui-component's title bar, unpainted, with the window buttons.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

use gpui::{App, InteractiveElement as _, IntoElement, RenderOnce, Styled as _, Window, div, px};

/// Tests set the desktop rather than read this machine's.
#[cfg(all(test, target_os = "linux"))]
pub use linux::Desktop;

/// How tall the chrome is, and the title bar row under it.
const HEIGHT: f32 = 44.0;

/// What tests find the chrome by.
pub const SELECTOR: &str = "window chrome";

/// The chrome across the top of the window. On macOS an unpainted band: a
/// press that then moves hands the window to the system's own drag, and a
/// double-click does what System Settings says a title bar's does. On Linux,
/// gpui-component's title bar without its paint, which moves, maximises and
/// closes the window; drawn only where the compositor and desktop draw none.
#[derive(IntoElement, Default)]
pub struct WindowChrome;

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
            .h(px(HEIGHT))
    }
}
