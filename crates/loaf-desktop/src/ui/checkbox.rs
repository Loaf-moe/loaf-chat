//! The design system's Checkbox: a 22px box beside its label. Checking it
//! rises the accent in from the box's bottom-right corner.

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName};

use crate::ui::focus_ring::focus_ring;
use crate::ui::motion::rise::{RiseFill, rise_timings};
use crate::ui::motion::use_toggle;
use crate::ui::text::TextStyle;
use crate::ui::theme::{ICON_SM, LINE_CONTROL, OPACITY_DISABLED, RADIUS_SM, Scheme};

/// What toggling runs, with the new state.
type OnToggle = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// The box's side.
const BOX: f32 = 22.0;

/// A box and its label; the whole row toggles it.
#[derive(IntoElement)]
pub struct Checkbox {
    /// Identifies it for clicks, its state and tests.
    id: ElementId,
    /// What it chooses.
    label: SharedString,
    /// Whether it's checked.
    checked: bool,
    /// Faded and ignoring clicks.
    disabled: bool,
    /// What toggling runs.
    on_toggle: Option<OnToggle>,
}

impl Checkbox {
    /// The checkbox `label`, `checked` or not.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            checked,
            disabled: false,
            on_toggle: None,
        }
    }

    /// Fades it out; clicks do nothing.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `handler` with the new state when the row is clicked.
    #[must_use]
    pub fn on_toggle(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (rising, sinking) = rise_timings();
        let checked = use_toggle(
            SharedString::from(format!("checkbox {} checked", self.label)),
            self.checked,
            rising,
            sinking,
            window,
            cx,
        );
        let live = !self.disabled;
        let next = !self.checked;
        let label_name = format!("checkbox {} label", self.label);
        let row_name = format!("checkbox {}", self.label);
        let edge = if self.checked {
            scheme.accent
        } else {
            scheme.border_strong
        };
        let focused = focus_ring(&scheme);
        div()
            .id(self.id)
            .debug_selector(move || row_name)
            .flex()
            .items_center()
            .gap(px(10.0))
            .when(!live, |row| row.opacity(OPACITY_DISABLED))
            .when_some(self.on_toggle.filter(|_| live), |row, handler| {
                row.cursor_pointer()
                    .tab_stop(true)
                    .focus_visible(move |style| style.shadow(focused))
                    .on_click(move |_, window, cx| handler(next, window, cx))
            })
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(BOX))
                    .rounded(RADIUS_SM)
                    .border(LINE_CONTROL)
                    .border_color(edge)
                    .shadow(if self.checked {
                        Vec::new()
                    } else {
                        vec![scheme.shadow_inset.into()]
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(RiseFill::new(scheme.surface, scheme.accent, checked, RADIUS_SM))
                    .when(self.checked, |tick| {
                        tick.child(
                            div()
                                .relative()
                                .child(Icon::new(IconName::Check).size(ICON_SM).text_color(scheme.on_accent)),
                        )
                    }),
            )
            .child(
                TextStyle::Body
                    .apply(div())
                    .debug_selector(move || label_name)
                    .text_color(scheme.ink)
                    .child(self.label),
            )
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{Context, IntoElement, Modifiers, Render, TestAppContext, Window, WindowAppearance};

    use super::*;
    use crate::test_support::themed_window;

    /// One checkbox, recording what it was toggled to.
    struct Form {
        toggled: Rc<Cell<Option<bool>>>,
    }

    impl Render for Form {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let toggled = Rc::clone(&self.toggled);
            Checkbox::new("remember", "remember me", false).on_toggle(move |on, _, _| toggled.set(Some(on)))
        }
    }

    #[gpui::test]
    fn clicking_the_label_checks_it(cx: &mut TestAppContext) {
        let toggled = Rc::new(Cell::new(None));
        let shared = Rc::clone(&toggled);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Form { toggled: shared });
        cx.run_until_parked();
        let label = cx.debug_bounds("checkbox remember me label").unwrap();
        cx.simulate_click(label.center(), Modifiers::none());
        assert_eq!(toggled.get(), Some(true));
    }
}
