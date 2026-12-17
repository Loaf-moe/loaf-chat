//! The design system's List row and the section header above a group of
//! rows: one line in a list you pick from, a channel, a person, a section.
//! A row is gpui-component's `ListItem` laid out to the design system's
//! page.

use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, div, point, prelude::FluentBuilder as _,
    px,
};
use gpui_component::Icon;
use gpui_component::list::ListItem;
pub use gpui_kit_assets::IconName;

use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::text::TextStyle;
use crate::ui::theme::{CONTROL_SM, ICON_SM, LINE_FOCUS, RADIUS_MD, SPACE_1, SPACE_2, SPACE_4, SPACE_10, Scheme};

/// What a click runs.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What sits at the start of a row.
#[derive(Clone)]
pub enum Lead {
    /// Nothing: the name starts at the row's padding.
    None,
    /// An `icon-sm` icon in `ink-muted`, `ink` when selected.
    Icon(IconName),
    /// An avatar, drawn at 24px.
    Avatar(Avatar),
}

/// Which of the design system's row states a row is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    /// Listed and openable: `ink-body`, the lead icon `ink-muted`.
    Plain,
    /// The one row the list has picked: `neutral-soft`, `ink` at weight 600.
    Selected,
    /// The picked row while the list has the keyboard's focus: as
    /// [`RowState::Selected`], with the focus ring inside its edge.
    Focused,
    /// Listed, but not openable from here: `ink-muted`, no hover, no press.
    Muted,
}

impl RowState {
    /// Whether it is the list's picked row, with the focus ring or without.
    const fn is_selected(self) -> bool {
        matches!(self, Self::Selected | Self::Focused)
    }
}

/// The colours a row's name and its lead icon are drawn in.
struct RowInks {
    /// The name's colour.
    name: Hsla,
    /// The lead icon's colour.
    icon: Hsla,
}

/// One row in a list: a name, what leads it, and an optional control at its end.
#[derive(IntoElement)]
pub struct ListRow {
    /// Identifies it for clicks and its state.
    id: ElementId,
    /// The name, kept as its owner typed it.
    name: SharedString,
    /// What sits before the name.
    lead: Lead,
    /// Its state: plain, selected, focused or muted.
    state: RowState,
    /// Belongs to the row above: `space-10` in from the start.
    nested: bool,
    /// The control at its end.
    end: Option<AnyElement>,
    /// What a click runs.
    on_click: Option<OnClick>,
}

impl ListRow {
    /// A row named `name`, with nothing leading it.
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            lead: Lead::None,
            state: RowState::Plain,
            nested: false,
            end: None,
            on_click: None,
        }
    }

    /// Sets what leads the name.
    #[must_use]
    pub fn lead(mut self, lead: Lead) -> Self {
        self.lead = lead;
        self
    }

    /// Puts it in `state`; [`RowState::Plain`] unless set.
    #[must_use]
    pub const fn state(mut self, state: RowState) -> Self {
        self.state = state;
        self
    }

    /// Indents it under the row above.
    #[must_use]
    pub const fn nested(mut self) -> Self {
        self.nested = true;
        self
    }

    /// Puts `control` at its end.
    #[must_use]
    pub fn end(mut self, control: impl IntoElement) -> Self {
        self.end = Some(control.into_any_element());
        self
    }

    /// Runs `handler` on a click, unless muted.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// The name's colour and the lead icon's, from `scheme`: `ink-muted`
    /// for both when muted, `ink` for both when selected, else `ink-body`
    /// and `ink-muted`.
    const fn inks(&self, scheme: &Scheme) -> RowInks {
        match self.state {
            RowState::Plain => RowInks {
                name: scheme.ink_body,
                icon: scheme.ink_muted,
            },
            RowState::Selected | RowState::Focused => RowInks {
                name: scheme.ink,
                icon: scheme.ink,
            },
            RowState::Muted => RowInks {
                name: scheme.ink_muted,
                icon: scheme.ink_muted,
            },
        }
    }

    /// The focus ring a focused row draws inside its edge: `line-focus` in
    /// `focus`; `None` in any other state.
    const fn focus_ring(&self, scheme: &Scheme) -> Option<BoxShadow> {
        match self.state {
            RowState::Focused => Some(BoxShadow {
                color: scheme.focus,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: LINE_FOCUS,
                inset: true,
            }),
            RowState::Plain | RowState::Selected | RowState::Muted => None,
        }
    }

    /// What tests find its state by: `list-row {name} selected` or
    /// `list-row {name} muted`; `None` for a plain row.
    fn state_name(&self) -> Option<String> {
        let state = match self.state {
            RowState::Plain => return None,
            RowState::Selected | RowState::Focused => "selected",
            RowState::Muted => "muted",
        };
        Some(format!("list-row {} {state}", self.name))
    }
}

impl RenderOnce for ListRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let inks = self.inks(&scheme);
        let selected = self.state.is_selected();
        let state_name = self.state_name();
        let ring = self.focus_ring(&scheme);
        let on_click = self.on_click.filter(|_| self.state != RowState::Muted);
        let pressable = on_click.is_some();
        let name = self.name.clone();
        let row_name = format!("list-row {name}");
        let text_name = format!("list-row {name} text");
        let lead: Option<AnyElement> = match self.lead {
            Lead::None => None,
            Lead::Icon(name) => Some(Icon::new(name).size(ICON_SM).text_color(inks.icon).into_any_element()),
            Lead::Avatar(avatar) => Some(avatar.size(AvatarSize::Xs).into_any_element()),
        };

        // gpui-component's item draws the hover and selected fills from the
        // theme (`Theme::wear_list_fills`) and takes no hover or press while
        // disabled: a muted row, and a label row with nothing to run. It
        // draws no selected fill while disabled, so a selected row stays
        // enabled; a selected item takes no hover fill, and with nothing to
        // run it takes no press.
        ListItem::new(self.id)
            .debug_selector(move || row_name)
            .selected(selected)
            .disabled(!pressable && !selected)
            .flex_none()
            .w_full()
            .min_w_0()
            .h(CONTROL_SM)
            .py_0()
            .pl(if self.nested { SPACE_10 } else { SPACE_2 })
            .pr(SPACE_2)
            .rounded(RADIUS_MD)
            .when_some(ring, |row, ring| row.shadow(vec![ring]))
            .when(pressable, gpui::Styled::cursor_pointer)
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .w_full()
                    .min_w_0()
                    .when_some(state_name, |row, state_name| {
                        row.child(div().debug_selector(move || state_name).absolute().inset_0())
                    })
                    .children(lead)
                    .child(
                        TextStyle::Body
                            .apply(div())
                            .debug_selector(move || text_name)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(inks.name)
                            .when(selected, |name| name.font_weight(FontWeight::SEMIBOLD))
                            .child(self.name),
                    )
                    .children(self.end),
            )
            .when_some(on_click, |row, handler| row.on_click(handler))
    }
}

/// The label over a group of rows: `eyebrow` in `ink-muted`.
#[derive(IntoElement)]
pub struct ListSection {
    /// What the group is called.
    label: SharedString,
    /// Nothing above it in its list: it sits `space-1` from the top.
    first: bool,
}

impl ListSection {
    /// The label `label`, with `space-4` above it.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            first: false,
        }
    }

    /// Marks it the first thing in its list: `space-1` above it.
    #[must_use]
    pub const fn first(mut self, first: bool) -> Self {
        self.first = first;
        self
    }

    /// How tall a section header is, first in its list or not.
    #[expect(clippy::arithmetic_side_effects, reason = "three small pixel lengths")]
    pub(crate) fn height(first: bool) -> Pixels {
        Self::space_above(first) + TextStyle::Eyebrow.face().line_height + SPACE_1
    }

    /// The space above the label.
    const fn space_above(first: bool) -> Pixels {
        if first { SPACE_1 } else { SPACE_4 }
    }
}

impl RenderOnce for ListSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let name = format!("list-section {}", self.label);
        TextStyle::Eyebrow
            .apply(div())
            .debug_selector(move || name)
            .flex_none()
            .w_full()
            .min_w_0()
            .pt(Self::space_above(self.first))
            .pb(SPACE_1)
            .px(SPACE_2)
            .truncate()
            .text_color(scheme.ink_muted)
            .child(TextStyle::Eyebrow.cased(self.label))
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{Context, Hsla, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::themed_window;

    /// How wide the test column is.
    const COLUMN: Pixels = px(240.0);

    /// Rows and sections in a column, with a counter behind two of the rows.
    struct Rows {
        clicks: Rc<Cell<u32>>,
    }

    impl Render for Rows {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let live = Rc::clone(&self.clicks);
            let dead = Rc::clone(&self.clicks);
            div()
                .debug_selector(|| "column".to_owned())
                .flex()
                .flex_col()
                .w(COLUMN)
                .child(ListSection::new("Channels").first(true))
                .child(
                    ListRow::new("general", "general")
                        .lead(Lead::Icon(IconName::Hash))
                        .state(RowState::Selected),
                )
                .child(
                    ListRow::new("random", "random")
                        .lead(Lead::Icon(IconName::Hash))
                        .on_click(move |_, _, _| live.set(live.get().saturating_add(1))),
                )
                .child(
                    ListRow::new("infra", "infra")
                        .state(RowState::Muted)
                        .on_click(move |_, _, _| dead.set(dead.get().saturating_add(1))),
                )
                .child(ListSection::new("Projects"))
                .child(ListRow::new("long", "a".repeat(200)).lead(Lead::Avatar(Avatar::room("!l:x", "long"))))
        }
    }

    /// Opens the rows in light; `clicks` counts clicks on the live and muted rows.
    fn open(cx: &mut TestAppContext, clicks: Rc<Cell<u32>>) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Rows { clicks });
        cx.run_until_parked();
        cx
    }

    /// Clicks the middle of what carries `selector`.
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_row_is_32_px_tall_and_shows_its_name(cx: &mut TestAppContext) {
        let cx = open(cx, Rc::default());
        let row = cx.debug_bounds("list-row random").unwrap();
        assert_eq!(row.size.height, CONTROL_SM);
        let name = cx.debug_bounds("list-row random text").unwrap();
        assert!(name.size.width > px(0.0), "{name:?}");
        assert!(row.contains(&name.center()), "{row:?} {name:?}");
    }

    #[gpui::test]
    fn a_selected_row_says_so(cx: &mut TestAppContext) {
        let cx = open(cx, Rc::default());
        assert!(cx.debug_bounds("list-row general selected").is_some());
        assert!(cx.debug_bounds("list-row random selected").is_none());
    }

    /// Whether the row labelled `selector` is painted `fill`, edge to edge.
    fn is_filled(cx: &mut VisualTestContext, selector: &'static str, fill: Hsla) -> bool {
        let row = cx.debug_bounds(selector).unwrap();
        cx.update(|window, _| {
            let row = row.scale(window.scale_factor());
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.bounds == row && quad.background == fill.into())
        })
    }

    #[gpui::test]
    fn a_selected_row_with_nothing_to_run_is_filled(cx: &mut TestAppContext) {
        let cx = open(cx, Rc::default());
        let fill = cx.update(|_, cx| cx.global::<Scheme>().neutral_soft);
        assert!(is_filled(cx, "list-row general", fill));
        assert!(!is_filled(cx, "list-row random", fill));
    }

    #[gpui::test]
    fn a_muted_row_ignores_a_click(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let cx = open(cx, Rc::clone(&clicks));
        assert!(cx.debug_bounds("list-row infra muted").is_some());
        click(cx, "list-row infra");
        assert_eq!(clicks.get(), 0);
    }

    #[gpui::test]
    fn a_click_runs_the_handler(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let cx = open(cx, Rc::clone(&clicks));
        click(cx, "list-row random");
        assert_eq!(clicks.get(), 1);
    }

    #[gpui::test]
    fn a_long_name_stays_inside_the_row(cx: &mut TestAppContext) {
        let cx = open(cx, Rc::default());
        let selector: &'static str = Box::leak(format!("list-row {}", "a".repeat(200)).into_boxed_str());
        let row = cx.debug_bounds(selector).unwrap();
        assert_eq!(row.size.width, COLUMN);
        let text: &'static str = Box::leak(format!("list-row {} text", "a".repeat(200)).into_boxed_str());
        let name = cx.debug_bounds(text).unwrap();
        assert!(name.right() <= row.right(), "{row:?} {name:?}");
    }

    #[gpui::test]
    fn the_first_section_sits_closer_to_the_top(cx: &mut TestAppContext) {
        let cx = open(cx, Rc::default());
        let first = cx.debug_bounds("list-section Channels").unwrap();
        let later = cx.debug_bounds("list-section Projects").unwrap();
        assert_eq!(first.size.height, ListSection::height(true));
        assert_eq!(later.size.height, ListSection::height(false));
        assert!(first.size.height < later.size.height, "{first:?} {later:?}");
    }

    /// One focused row in a column.
    struct FocusedRow;

    impl Render for FocusedRow {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .w(COLUMN)
                .child(ListRow::new("design", "design").state(RowState::Focused))
        }
    }

    #[gpui::test]
    fn a_focused_row_is_filled_and_ringed(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| FocusedRow);
        cx.run_until_parked();
        let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
        assert!(is_filled(cx, "list-row design", scheme.neutral_soft));
        assert!(cx.debug_bounds("list-row design selected").is_some());
        // gpui gives tests no way to read a painted shadow, so this checks
        // the ring the row draws with.
        let ring = ListRow::new("design", "design")
            .state(RowState::Focused)
            .focus_ring(&scheme)
            .map(|ring| (ring.color, ring.spread_radius, ring.inset));
        assert_eq!(ring, Some((scheme.focus, LINE_FOCUS, true)));
        let unringed = ListRow::new("design", "design")
            .state(RowState::Selected)
            .focus_ring(&scheme);
        assert!(unringed.is_none());
    }
}
