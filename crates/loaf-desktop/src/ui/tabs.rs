//! The design system's Tabs: a segmented pill switching between two to five
//! views of the same place. The selected tab's pill rises in.

use alloc::rc::Rc;
use alloc::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::ui::badge::Count;
use crate::ui::focus_ring::focus_ring;
use crate::ui::motion::rise::{RiseFill, rise_timings};
use crate::ui::motion::use_toggle;
use crate::ui::text::TextStyle;
use crate::ui::theme::{CONTROL_SM, LINE_HAIRLINE, RADIUS_FULL, SPACE_1, SPACE_2, SPACE_4, Scheme};

/// What selecting a tab runs, with its index.
type OnSelect = Box<dyn Fn(usize, &mut Window, &mut App)>;

/// One tab: its label and its count, if any.
struct Tab {
    /// Its label, one word where possible.
    label: SharedString,
    /// Its count, if any.
    count: Option<Count>,
}

/// The tab row.
#[derive(IntoElement)]
pub struct Tabs {
    /// Identifies it for its state.
    id: ElementId,
    /// The tabs, in order.
    entries: Vec<Tab>,
    /// Which one is selected.
    selected: usize,
    /// What selecting a tab runs.
    on_select: Option<OnSelect>,
}

impl Tabs {
    /// An empty row with the tab at `selected` chosen; add tabs with [`Tabs::tab`].
    pub fn new(id: impl Into<ElementId>, selected: usize) -> Self {
        Self {
            id: id.into(),
            entries: Vec::new(),
            selected,
            on_select: None,
        }
    }

    /// Adds a tab reading `label`.
    #[must_use]
    pub fn tab(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Tab {
            label: label.into(),
            count: None,
        });
        self
    }

    /// Adds a tab reading `label` with `count` beside it.
    #[must_use]
    pub fn tab_with_count(mut self, label: impl Into<SharedString>, count: Option<Count>) -> Self {
        self.entries.push(Tab {
            label: label.into(),
            count,
        });
        self
    }

    /// Runs `handler` with a tab's index when it's clicked.
    #[must_use]
    pub fn on_select(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (rising, sinking) = rise_timings();
        let handler = self.on_select.map(Rc::new);
        let tabs: Vec<AnyElement> = self
            .entries
            .into_iter()
            .enumerate()
            .map(|(index, tab)| {
                let selected = index == self.selected;
                let key = ElementId::NamedChild(Arc::new(self.id.clone()), SharedString::from(format!("tab {index}")));
                let coverage = use_toggle(key.clone(), selected, rising, sinking, window, cx);
                let name = tab.label.clone();
                let focused = focus_ring(&scheme);
                let shadow = if selected {
                    vec![scheme.shadow_sm.into()]
                } else {
                    Vec::new()
                };
                let hover_ink = scheme.ink;
                TextStyle::Label
                    .apply(div())
                    .id(key)
                    .debug_selector(move || format!("tab {name}"))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .h(CONTROL_SM)
                    .px(SPACE_4)
                    .rounded(RADIUS_FULL)
                    .shadow(shadow)
                    .text_color(if selected { scheme.ink } else { scheme.ink_muted })
                    .hover(move |style| style.text_color(hover_ink))
                    .child(RiseFill::new(
                        gpui::transparent_black(),
                        scheme.surface,
                        coverage,
                        RADIUS_FULL,
                    ))
                    .child(div().relative().child(tab.label))
                    .children(tab.count.map(|count| div().relative().child(count)))
                    .when_some(handler.clone(), |tab, handler| {
                        tab.cursor_pointer()
                            .tab_stop(true)
                            .focus_visible(move |style| style.shadow(focused))
                            .on_click(move |_, window, cx| handler(index, window, cx))
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .gap(SPACE_1)
            .p(px(4.0))
            .rounded(RADIUS_FULL)
            .bg(scheme.surface_sunken)
            .border(LINE_HAIRLINE)
            .border_color(scheme.border)
            .children(tabs)
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{Context, IntoElement, Modifiers, Render, TestAppContext, Window, WindowAppearance};

    use super::*;
    use crate::test_support::themed_window;

    /// Two tabs, recording which was picked.
    struct Views {
        picked: Rc<Cell<Option<usize>>>,
    }

    impl Render for Views {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let picked = Rc::clone(&self.picked);
            Tabs::new("views", 0)
                .tab("chats")
                .tab("people")
                .on_select(move |index, _, _| picked.set(Some(index)))
        }
    }

    #[gpui::test]
    fn clicking_a_tab_selects_it(cx: &mut TestAppContext) {
        let picked = Rc::new(Cell::new(None));
        let shared = Rc::clone(&picked);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Views { picked: shared });
        cx.run_until_parked();
        let tab = cx.debug_bounds("tab people").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        assert_eq!(picked.get(), Some(1));
    }
}
