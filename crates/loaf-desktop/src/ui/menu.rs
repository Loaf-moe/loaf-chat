//! The design system's Menu: the rows of a floating list of choices. It is
//! drawn on a [`Popover::menu`](crate::ui::popover::Popover::menu) ground by
//! the control that opens it.

use alloc::rc::Rc;

use crate::ui::icon::IconName;
use gpui::{
    App, BoxShadow, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;

use crate::ui::fonts;
use crate::ui::theme::{CONTROL_SM, ICON_SM, LINE_FOCUS, RADIUS_MD, SPACE_2, Scheme};

/// How many rows a menu shows before it scrolls.
const ROWS_SHOWN: f32 = 8.0;

/// What picking a row runs, with the row's place in the menu.
type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A floating list's rows, one of them chosen.
#[derive(IntoElement)]
pub struct Menu {
    /// What it lists: how tests find it.
    name: SharedString,
    /// Each row's words.
    rows: Vec<SharedString>,
    /// The row that is the current choice.
    chosen: Option<usize>,
    /// The row the up and down keys are at.
    highlighted: Option<usize>,
    /// What picking a row runs.
    on_pick: Option<OnPick>,
}

impl Menu {
    /// The menu named `name` of `rows`, with the row at `chosen` marked.
    pub fn new(name: impl Into<SharedString>, rows: Vec<SharedString>, chosen: Option<usize>) -> Self {
        Self {
            name: name.into(),
            rows,
            chosen,
            highlighted: None,
            on_pick: None,
        }
    }

    /// Draws the focus ring in the row at `row`.
    #[must_use]
    pub const fn highlighted(mut self, row: Option<usize>) -> Self {
        self.highlighted = row;
        self
    }

    /// Runs `handler` with the place of the row that is clicked.
    #[must_use]
    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Menu {
    #[expect(clippy::float_arithmetic, reason = "a row's height times a count of rows")]
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (chosen, highlighted, on_pick) = (self.chosen, self.highlighted, self.on_pick);
        let rows = self.rows.into_iter().enumerate().map(move |(place, words)| {
            let is_chosen = chosen == Some(place);
            let is_highlighted = highlighted == Some(place);
            let selector = format!("menu-row {words}");
            let pick = on_pick.clone();
            div()
                .id(("menu-row", place))
                .debug_selector(move || selector)
                .flex_none()
                .w_full()
                .min_w_0()
                .h(CONTROL_SM)
                .px(SPACE_2)
                .flex()
                .items_center()
                .gap(SPACE_2)
                .rounded(RADIUS_MD)
                .cursor_pointer()
                .font_family(fonts::BODY)
                .text_size(px(13.0))
                .line_height(px(18.0))
                .text_color(if is_chosen { scheme.ink } else { scheme.ink_body })
                .when(is_chosen, |row| row.font_weight(FontWeight::SEMIBOLD))
                .hover(|row| row.bg(scheme.surface_sunken))
                .when(is_highlighted, |row| {
                    let marker = format!("menu-row {words} highlighted");
                    row.bg(scheme.surface_sunken)
                        .shadow(vec![BoxShadow {
                            color: scheme.focus,
                            offset: point(px(0.0), px(0.0)),
                            blur_radius: px(0.0),
                            spread_radius: LINE_FOCUS,
                            inset: true,
                        }])
                        .child(div().debug_selector(move || marker).absolute())
                })
                .child(div().flex_1().min_w_0().truncate().child(words.clone()))
                .when(is_chosen, |row| {
                    let marker = format!("menu-row {words} chosen");
                    row.child(
                        div()
                            .debug_selector(move || marker)
                            .flex_none()
                            .size(ICON_SM)
                            .child(Icon::new(IconName::Check).size(ICON_SM).text_color(scheme.ink)),
                    )
                })
                .when_some(pick, |row, pick| {
                    row.on_click(move |_, window, cx| pick(place, window, cx))
                })
        });
        let tallest = px(f32::from(CONTROL_SM) * ROWS_SHOWN);
        div()
            .id(SharedString::from(format!("menu {}", self.name)))
            .flex()
            .flex_col()
            .w_full()
            .max_h(tallest)
            .overflow_y_scroll()
            .children(rows)
    }
}
