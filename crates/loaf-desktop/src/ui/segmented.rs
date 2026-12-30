//! The design system's Segmented: a choice between a few short options
//! that are all in view, applied at once.

use alloc::rc::Rc;
use alloc::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
    px,
};

use crate::ui::focus_ring::focus_ring;
use crate::ui::text::TextStyle;
use crate::ui::theme::{OPACITY_DISABLED, RADIUS_FULL, Scheme};
use crate::ui::tooltip::build_tooltip;

/// How tall an option is.
const OPTION_HEIGHT: f32 = 28.0;

/// The track's padding, and the space between options.
const TRACK_GAP: f32 = 2.0;

/// What choosing an option runs, with what it stands for.
type OnChange<Choice> = Rc<dyn Fn(Choice, &mut Window, &mut App)>;

/// The options side by side in a pill, one of them chosen. It fills the
/// width it is given.
#[derive(IntoElement)]
pub struct Segmented<Choice: Clone + PartialEq + 'static> {
    /// Identifies it for its state.
    id: ElementId,
    /// What the choice is of, which names it to tests.
    label: SharedString,
    /// The options, in order: what each stands for, and what it reads.
    options: Vec<(Choice, SharedString)>,
    /// What the chosen one stands for.
    chosen: Choice,
    /// The options that can't be chosen, each with why.
    unavailable: Vec<(Choice, SharedString)>,
    /// What choosing an option runs.
    on_change: Option<OnChange<Choice>>,
}

impl<Choice: Clone + PartialEq + 'static> Segmented<Choice> {
    /// The choice of `label` between `options`, each what it stands for
    /// and what it reads, with the one that stands for `chosen` chosen.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        options: impl IntoIterator<Item = (Choice, SharedString)>,
        chosen: Choice,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options.into_iter().collect(),
            chosen,
            unavailable: Vec::new(),
            on_change: None,
        }
    }

    /// Makes the option that stands for `choice` one that can't be chosen,
    /// for the reason `why`, shown on hover.
    #[must_use]
    pub fn unavailable(mut self, choice: Choice, why: impl Into<SharedString>) -> Self {
        self.unavailable.push((choice, why.into()));
        self
    }

    /// Why the option that stands for `choice` can't be chosen; `None` when
    /// it can.
    fn why_unavailable(&self, choice: &Choice) -> Option<&SharedString> {
        self.unavailable
            .iter()
            .find(|(unavailable, _)| unavailable == choice)
            .map(|(_, why)| why)
    }

    /// What the nearest option that can be chosen stands for, `step` by
    /// `step` from the one at `chosen`: where the arrows move the choice.
    fn neighbour(&self, chosen: Option<usize>, step: fn(usize) -> Option<usize>) -> Option<Choice> {
        let mut index = chosen?;
        loop {
            index = step(index)?;
            let (choice, _) = self.options.get(index)?;
            if self.why_unavailable(choice).is_none() {
                return Some(choice.clone());
            }
        }
    }

    /// Runs `handler` with what an option stands for when it is chosen, by
    /// a click or by the left and right arrows.
    #[must_use]
    pub fn on_change(mut self, handler: impl Fn(Choice, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl<Choice: Clone + PartialEq + 'static> RenderOnce for Segmented<Choice> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let chosen = self.options.iter().position(|(choice, _)| *choice == self.chosen);
        let (before, after) = (
            self.neighbour(chosen, |index| index.checked_sub(1)),
            self.neighbour(chosen, |index| index.checked_add(1)),
        );
        let whys: Vec<Option<SharedString>> = self
            .options
            .iter()
            .map(|(choice, _)| self.why_unavailable(choice).cloned())
            .collect();
        let options: Vec<AnyElement> = self
            .options
            .into_iter()
            .zip(whys)
            .enumerate()
            .map(|(index, ((choice, option), why))| {
                let is_chosen = Some(index) == chosen;
                let key =
                    ElementId::NamedChild(Arc::new(self.id.clone()), SharedString::from(format!("option {index}")));
                let name = format!("segmented {} {option}", self.label);
                let chosen_name = format!("{name} chosen");
                let unavailable_name = format!("{name} unavailable");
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
                    .when(why.is_none(), |chip| {
                        chip.hover(move |style| style.text_color(hover_ink))
                    })
                    .when(is_chosen, |chip| {
                        chip.bg(scheme.surface).shadow(vec![scheme.shadow_sm.into()])
                    })
                    .child(
                        div()
                            .when(is_chosen, |words| words.debug_selector(move || chosen_name))
                            .child(option),
                    )
                    .when_some(why.clone(), |chip, why| {
                        chip.opacity(OPACITY_DISABLED)
                            .child(div().debug_selector(move || unavailable_name))
                            .tooltip(move |window, cx| build_tooltip(why.clone(), window, cx))
                    })
                    .when_some(self.on_change.clone().filter(|_| why.is_none()), |chip, handler| {
                        chip.cursor_pointer()
                            .track_focus(&focus.tab_stop(true))
                            .focus_visible(move |style| style.shadow(focused))
                            .on_click(move |_, window, cx| handler(choice.clone(), window, cx))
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
                        "left" => before.clone(),
                        "right" => after.clone(),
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
                Segmented::new(
                    "picture",
                    "picture",
                    [(0_usize, "fill".into()), (1, "fit".into())],
                    self.chosen.get(),
                )
                .on_change(move |index, _, cx| {
                    chosen.set(index);
                    view.update(cx, |_, cx| cx.notify());
                }),
            )
        }
    }

    /// "fill / fit / stretch" in a 240px column, "fit" unavailable,
    /// keeping the choice.
    struct Unavailable {
        chosen: Rc<Cell<usize>>,
    }

    impl Render for Unavailable {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let chosen = Rc::clone(&self.chosen);
            let view = cx.entity();
            div().w(px(240.0)).child(
                Segmented::new(
                    "picture",
                    "picture",
                    [(0_usize, "fill".into()), (1, "fit".into()), (2, "stretch".into())],
                    self.chosen.get(),
                )
                .unavailable(1, "too big")
                .on_change(move |index, _, cx| {
                    chosen.set(index);
                    view.update(cx, |_, cx| cx.notify());
                }),
            )
        }
    }

    /// Opens the choice with "fit" unavailable and "fill" chosen.
    fn open_unavailable(cx: &mut TestAppContext) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
        let held = Rc::new(Cell::new(0));
        let shared = Rc::clone(&held);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Unavailable { chosen: shared });
        cx.run_until_parked();
        (held, cx)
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
    fn clicking_an_unavailable_option_chooses_nothing(cx: &mut TestAppContext) {
        let (chosen, cx) = open_unavailable(cx);

        let fit = bounds(cx, "segmented picture fit");
        cx.simulate_click(fit.center(), Modifiers::none());

        assert_eq!(chosen.get(), 0);
    }

    #[gpui::test]
    fn the_arrows_pass_over_an_unavailable_option(cx: &mut TestAppContext) {
        let (chosen, cx) = open_unavailable(cx);
        cx.update(Window::focus_next);

        cx.simulate_keystrokes("right");
        assert_eq!(chosen.get(), 2);
        cx.simulate_keystrokes("left");
        assert_eq!(chosen.get(), 0);
    }

    #[gpui::test]
    fn an_unavailable_option_is_marked(cx: &mut TestAppContext) {
        let (_, cx) = open_unavailable(cx);

        assert!(cx.debug_bounds("segmented picture fit unavailable").is_some());
        assert!(cx.debug_bounds("segmented picture fill unavailable").is_none());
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
