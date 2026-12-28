//! A test window drawn by a real text system reports the glyphs it painted,
//! as sprites.

use alloc::borrow::Cow;
use alloc::sync::Arc;

use gpui::{
    Context, Hsla, IntoElement, ParentElement as _, PlatformTextSystem as _, Render, Styled as _, TestAppContext,
    TestDispatcher, Window, div, rgb,
};
use gpui_wgpu::CosmicTextSystem;

use crate::support::{OUTFIT, OUTFIT_FAMILY};

/// A test app whose windows shape and paint text with Outfit.
pub fn real_text() -> TestAppContext {
    let text_system = CosmicTextSystem::new_without_system_fonts(OUTFIT_FAMILY);
    text_system.add_fonts(vec![Cow::Borrowed(OUTFIT)]).unwrap();
    TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text_system))
}

/// The ink of the words.
fn ink() -> Hsla {
    rgb(0xff_00_00).into()
}

/// `words` in Outfit and ink.
struct Words(&'static str);

impl Render for Words {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().font_family(OUTFIT_FAMILY).text_color(ink()).child(self.0)
    }
}

#[test]
fn a_line_paints_a_glyph_per_letter_in_its_colour() {
    let mut cx = real_text();
    let (_, cx) = cx.add_window_view(|_, _| Words("bread"));
    cx.run_until_parked();

    let glyphs = cx.update(|window, _| window.painted_sprites());

    assert_eq!(glyphs.len(), 5, "{glyphs:?}");
    assert!(glyphs.iter().all(|glyph| glyph.color == ink()), "{glyphs:?}");
}

#[test]
fn a_window_without_words_paints_no_glyph() {
    let mut cx = real_text();
    let (_, cx) = cx.add_window_view(|_, _| Words(""));
    cx.run_until_parked();

    assert_eq!(cx.update(|window, _| window.painted_sprites()), []);
}
