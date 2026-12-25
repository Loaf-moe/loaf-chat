//! The design system's Segmented: a choice between two or three short
//! options that are all in view, applied at once.

use alloc::rc::Rc;
use alloc::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
    px,
};

use crate::ui::focus_ring::focus_ring;
use crate::ui::text::TextStyle;
use crate::ui::theme::{RADIUS_FULL, Scheme};

/// How tall an option is.
const OPTION_HEIGHT: f32 = 28.0;

/// The track's padding, and the space between options.
const TRACK_GAP: f32 = 2.0;

/// What choosing an option runs, with its index.
type OnChange = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The options side by side in a pill, one of them chosen. It fills the
/// width it is given.
#[derive(IntoElement)]
pub struct Segmented {
    /// Identifies it for its state.
    id: ElementId,
    /// What the choice is of, which names it to tests.
    label: SharedString,
    /// The options, in order.
    options: Vec<SharedString>,
    /// Which one is chosen.
    chosen: usize,
    /// What choosing an option runs.
    on_change: Option<OnChange>,
}

impl Segmented {
    /// The choice of `label` between `options`, the one at `chosen`
    /// chosen.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        options: impl IntoIterator<Item = SharedString>,
        chosen: usize,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options.into_iter().collect(),
            chosen,
            on_change: None,
        }
    }

    /// Runs `handler` with an option's index when it is chosen, by a click
    /// or by the left and right arrows.
    #[must_use]
    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (chosen, last) = (self.chosen, self.options.len().saturating_sub(1));
        let options: Vec<AnyElement> = self
            .options
            .into_iter()
            .enumerate()
            .map(|(index, option)| {
                let is_chosen = index == chosen;
                let key =
                    ElementId::NamedChild(Arc::new(self.id.clone()), SharedString::from(format!("option {index}")));
                let name = format!("segmented {} {option}", self.label);
                let chosen_name = format!("{name} chosen");
                let focus_key =
                    ElementId::NamedChild(Arc::new(self.id.clone()), SharedString::from(format!("focus {index}")));
                let focus = window
                    .use_keyed_state(focus_key, cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone();
                let focused = focus_ring(&scheme);
                let hover_ink = scheme.ink;
                TextStyle::BodySm
                    .apply(div())
                    .id(key)
                    .debug_selector(move || name)
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(OPTION_HEIGHT))
                    .rounded(RADIUS_FULL)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if is_chosen { scheme.ink } else { scheme.ink_muted })
                    .hover(move |style| style.text_color(hover_ink))
                    .when(is_chosen, |chip| {
                        chip.bg(scheme.surface).shadow(vec![scheme.shadow_sm.into()])
                    })
                    .child(
                        div()
                            .when(is_chosen, |words| words.debug_selector(move || chosen_name))
                            .child(option),
                    )
                    .when_some(self.on_change.clone(), |chip, handler| {
                        chip.cursor_pointer()
                            .track_focus(&focus.tab_stop(true))
                            .focus_visible(move |style| style.shadow(focused))
                            .on_click(move |_, window, cx| handler(index, window, cx))
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .id(self.id)
            .flex()
            .w_full()
            .gap(px(TRACK_GAP))
            .p(px(TRACK_GAP))
            .rounded(RADIUS_FULL)
            .bg(scheme.surface_sunken)
            .when_some(self.on_change, |track, handler| {
                track.on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let moved = match event.keystroke.key.as_str() {
                        "left" => chosen.checked_sub(1),
                        "right" => Some(chosen.saturating_add(1)).filter(|next| *next <= last),
                        _ => None,
                    };
                    if let Some(next) = moved {
                        handler(next, window, cx);
                        cx.stop_propagation();
                    }
                })
            })
            .children(options)
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, WindowAppearance};

    use super::*;
    use crate::test_support::{bounds, themed_window};

    /// "fill / fit" in a 240px column, keeping the choice.
    struct Picture {
        chosen: Rc<Cell<usize>>,
    }

    impl Render for Picture {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let chosen = Rc::clone(&self.chosen);
            let view = cx.entity();
            div().w(px(240.0)).child(
                Segmented::new("picture", "picture", ["fill".into(), "fit".into()], self.chosen.get()).on_change(
                    move |index, _, cx| {
                        chosen.set(index);
                        view.update(cx, |_, cx| cx.notify());
                    },
                ),
            )
        }
    }

    /// Opens the choice with the option at `chosen` chosen.
    fn open(cx: &mut TestAppContext, chosen: usize) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
        let held = Rc::new(Cell::new(chosen));
        let shared = Rc::clone(&held);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Picture { chosen: shared });
        cx.run_until_parked();
        (held, cx)
    }

    #[gpui::test]
    fn clicking_an_option_chooses_it(cx: &mut TestAppContext) {
        let (chosen, cx) = open(cx, 0);

        let fit = bounds(cx, "segmented picture fit");
        cx.simulate_click(fit.center(), Modifiers::none());

        assert_eq!(chosen.get(), 1);
    }

    #[gpui::test]
    fn the_chosen_option_is_marked(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, 1);

        assert!(cx.debug_bounds("segmented picture fit chosen").is_some());
        assert!(cx.debug_bounds("segmented picture fill chosen").is_none());
    }

    #[gpui::test]
    fn the_arrows_move_the_choice_and_stop_at_the_ends(cx: &mut TestAppContext) {
        let (chosen, cx) = open(cx, 0);
        cx.update(Window::focus_next);

        cx.simulate_keystrokes("left");
        assert_eq!(chosen.get(), 0);
        cx.simulate_keystrokes("right");
        assert_eq!(chosen.get(), 1);
        cx.simulate_keystrokes("right");
        assert_eq!(chosen.get(), 1);
        cx.simulate_keystrokes("left");
        assert_eq!(chosen.get(), 0);
    }

    #[gpui::test]
    fn the_options_share_the_width(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, 0);

        let (fill, fit) = (
            bounds(cx, "segmented picture fill"),
            bounds(cx, "segmented picture fit"),
        );

        assert_eq!(fill.size, fit.size);
        assert_eq!(fill.size.height, px(OPTION_HEIGHT));
        // The column's 240px less the track's padding on each side.
        assert_eq!((fill.left(), fit.right()), (px(2.0), px(238.0)));
    }
}
