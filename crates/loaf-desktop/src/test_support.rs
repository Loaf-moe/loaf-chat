//! What the crate's unit tests share: a themed test window.
#![cfg(test)]

use alloc::sync::Arc;

use gpui::{
    Bounds, I420Planes, Pixels, SurfaceSource, TestAppContext, VideoRotation, VideoStream, VisualTestContext,
    YuvMatrix, YuvRange,
};

use crate::ui::fonts;
use crate::ui::theme::Theme;
#[cfg(target_os = "linux")]
use crate::ui::window_chrome::Desktop;

/// A grey picture of four pixels.
struct Grey;

impl I420Planes for Grey {
    fn width(&self) -> u32 {
        2
    }

    fn height(&self) -> u32 {
        2
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        if index == 0 { (&[128; 4], 2) } else { (&[128; 1], 1) }
    }
}

/// One frame of a grey picture.
pub fn grey_frame() -> SurfaceSource {
    VideoStream::new()
        .frame(Arc::new(Grey), YuvMatrix::Bt709, YuvRange::Limited, VideoRotation::None)
        .unwrap()
        .into()
}

/// Opens a test window on the root `build` makes, with the theme for
/// `appearance`, the fonts and gpui-component ready.
pub fn themed_window<V>(
    cx: &mut TestAppContext,
    appearance: gpui::WindowAppearance,
    build: impl FnOnce(&mut gpui::Window, &mut gpui::Context<V>) -> V,
) -> (gpui::Entity<V>, &mut gpui::VisualTestContext)
where
    V: gpui::Render,
{
    cx.update(|cx| {
        gpui_component::init(cx);
        fonts::register(cx).unwrap();
        Theme::register(cx);
        Theme::apply(appearance, cx);
        // Whatever desktop runs the tests, they see one that stacks.
        #[cfg(target_os = "linux")]
        cx.set_global(Desktop::Stacking);
    });
    cx.add_window_view(build)
}

/// Where `selector` draws.
///
/// # Panics
///
/// When nothing carries `selector`.
pub fn bounds(cx: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} isn't drawn"))
}

/// Draws the window's next frame: what asked for another frame, as a
/// popover does to place itself by its anchor, is drawn.
pub fn draw_frame(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}
