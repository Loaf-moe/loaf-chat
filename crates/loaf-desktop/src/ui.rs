//! Loaf's design system for the desktop: tokens, fonts and components.
//! Feature code lays these out and never reads a token, sets a font, colour
//! or text size, or uses gpui-component directly.

pub mod assets;
pub mod avatar;
pub mod badge;
pub mod banner;
pub mod brand_panel;
pub mod button;
pub mod card;
pub mod checkbox;
pub mod error_note;
pub mod eyebrow;
pub mod field_note;
pub mod focus_ring;
pub mod fonts;
pub mod heading;
pub mod icon_button;
pub mod input;
pub mod logo;
pub mod motion;
pub mod spinner;
pub mod subtitle;
pub mod surface;
pub mod switch;
pub mod tabs;
pub mod text;
pub mod theme;
pub mod user_id_title;
pub mod window_chrome;

/// The UI kit renders in both appearances, and buttons honour `disabled`.
#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{
        Context, IntoElement, Modifiers, ParentElement as _, Render, Styled as _, TestAppContext, Window,
        WindowAppearance, div,
    };

    use gpui::{AppContext as _, Entity};
    use gpui_component::input::InputState;

    use super::brand_panel::BrandPanel;
    use super::button::{Button, Variant};
    use super::error_note::ErrorNote;
    use super::eyebrow::Eyebrow;
    use super::field_note::FieldNote;
    use super::heading::Heading;
    use super::input::Input;
    use super::spinner::Spinner;
    use super::subtitle::Subtitle;
    use super::surface::Surface;
    use super::text::TextStyle;
    use super::user_id_title::UserIdTitle;
    use crate::test_support::themed_window;

    /// Every component, with a counter behind two buttons.
    struct Gallery {
        clicks: Rc<Cell<u32>>,
        field: Entity<InputState>,
    }

    impl Gallery {
        fn new(clicks: Rc<Cell<u32>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let field = cx.new(|cx| InputState::new(window, cx));
            Self { clicks, field }
        }
    }

    impl Render for Gallery {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let live = Rc::clone(&self.clicks);
            let dead = Rc::clone(&self.clicks);
            Surface::new(
                div().size_full().flex().child(BrandPanel).child(
                    div()
                        .flex()
                        .flex_col()
                        .w_64()
                        .child(Eyebrow::new("SIGNED IN"))
                        .child(UserIdTitle::new("@alice", ":loaf.moe"))
                        .child(Heading::new(TextStyle::DisplayMd, "Sign").emphasis("in"))
                        .child(Subtitle::new("to loaf.moe"))
                        .child(FieldNote::new("lookup", "found loaf.moe"))
                        .child(ErrorNote::new("that username and password don't match"))
                        .child(Spinner)
                        .child(Input::new("note", &self.field).disabled(false))
                        .child(
                            Button::new("go", "go")
                                .full_width()
                                .on_click(move |_, _, _| live.set(live.get().saturating_add(1))),
                        )
                        .child(
                            Button::new("stop", "stop")
                                .variant(Variant::Outline)
                                .full_width()
                                .disabled(true)
                                .on_click(move |_, _, _| dead.set(dead.get().saturating_add(1))),
                        )
                        .child(Button::new("back", "back").variant(Variant::Ghost)),
                ),
            )
        }
    }

    fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::none());
    }

    #[gpui::test]
    fn renders_light(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(clicks, window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("button go").is_some());
    }

    #[gpui::test]
    fn renders_dark(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = themed_window(cx, WindowAppearance::Dark, |window, cx| {
            Gallery::new(clicks, window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("button back").is_some());
    }

    #[gpui::test]
    fn button_click_runs(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let counter = Rc::clone(&clicks);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(counter, window, cx)
        });
        cx.run_until_parked();
        click(cx, "button go");
        assert_eq!(clicks.get(), 1);
    }

    #[gpui::test]
    fn button_disabled_ignores_click(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let counter = Rc::clone(&clicks);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(counter, window, cx)
        });
        cx.run_until_parked();
        click(cx, "button stop");
        assert_eq!(clicks.get(), 0);
    }

    #[gpui::test]
    fn link_is_taller_than_its_padding(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(clicks, window, cx)
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("button back").unwrap();
        assert!(bounds.size.height > gpui::px(8.0), "the label adds height: {bounds:?}");
    }
}
