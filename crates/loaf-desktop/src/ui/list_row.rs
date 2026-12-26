//! The design system's List row and the section header above a group of
//! rows: one line in a list you pick from, a channel, a person, a section.
//! A row is gpui-component's `ListItem` laid out to the design system's
//! page.

use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;
use gpui_component::list::ListItem;
pub use gpui_kit_assets::IconName;

use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::text::TextStyle;
use crate::ui::theme::{CONTROL_SM, ICON_SM, LINE_FOCUS, RADIUS_MD, SPACE_1, SPACE_2, SPACE_4, SPACE_10, Scheme};

/// What a click runs.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
/// What a right-click runs.
type OnSecondaryClick = Box<dyn Fn(&mut Window, &mut App)>;

/// What sits at the start of a row.
#[derive(Clone)]
pub enum Lead {
    /// Nothing: the name starts at the row's padding.
    None,
    /// An `icon-sm` icon in `ink-muted`, `ink` when selected.
    Icon(IconName),
    /// An avatar, drawn at 24px.
    Avatar(Avatar),
    /// Nothing drawn, as wide as an avatar: the name starts where the
    /// names of the avatar rows around it start.
    Blank,
}

/// Which of the design system's row states a row is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    /// Listed and openable: `ink-body`, the lead icon `ink-muted`.
    Plain,
    /// The row the up and down keys are at, not open: as a hovered
    /// [`RowState::Plain`] row, with the focus ring inside its edge.
    Highlighted,
    /// The one row the list has open: `neutral-soft`, `ink` at weight 600.
    Selected,
    /// The open row while the keyboard is at it: as
    /// [`RowState::Selected`], with the focus ring inside its edge.
    Focused,
    /// Listed, but not openable from here: `ink-muted`, no hover, no press.
    Muted,
}

impl RowState {
    /// Whether it is the list's open row, with the focus ring or without.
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
    /// Its state: plain, highlighted, selected, focused or muted.
    state: RowState,
    /// Belongs to the row above: `space-10` in from the start.
    nested: bool,
    /// The control at its end.
    end: Option<AnyElement>,
    /// What a click runs.
    on_click: Option<OnClick>,
    /// What a right-click runs.
    on_secondary_click: Option<OnSecondaryClick>,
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
            on_secondary_click: None,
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

    /// Runs `handler` on a right-click, in any state: a muted row's too.
    #[must_use]
    pub fn on_secondary_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_secondary_click = Some(Box::new(handler));
        self
    }

    /// Whether it is led by the avatar of a person speaking in a call.
    fn is_speaking(&self) -> bool {
        matches!(&self.lead, Lead::Avatar(avatar) if avatar.is_ringed())
    }

    /// Whether it is led by the avatar of a person in a call whose
    /// microphone is off.
    fn is_microphone_off(&self) -> bool {
        matches!(&self.lead, Lead::Avatar(avatar) if avatar.is_muted())
    }

    /// The name's colour and the lead icon's, from `scheme`: `ink` for the
    /// name of a person speaking; else `ink-muted` for both when muted,
    /// `ink` for both when selected, else `ink-body` and `ink-muted`.
    fn inks(&self, scheme: &Scheme) -> RowInks {
        if self.is_speaking() {
            return RowInks {
                name: scheme.ink,
                icon: scheme.ink_muted,
            };
        }
        match self.state {
            RowState::Plain | RowState::Highlighted => RowInks {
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

    /// The focus ring a highlighted or focused row draws inside its edge:
    /// `line-focus` in `focus`; `None` in any other state.
    const fn focus_ring(&self, scheme: &Scheme) -> Option<BoxShadow> {
        match self.state {
            RowState::Highlighted | RowState::Focused => Some(BoxShadow {
                color: scheme.focus,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: LINE_FOCUS,
                inset: true,
            }),
            RowState::Plain | RowState::Selected | RowState::Muted => None,
        }
    }
}

impl RowState {
    /// What tests find a row in this state by, after `list-row {name} `:
    /// `highlighted`, `selected` or `muted`; `None` for a plain row.
    const fn selector_word(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Highlighted => Some("highlighted"),
            Self::Selected | Self::Focused => Some("selected"),
            Self::Muted => Some("muted"),
        }
    }
}

impl RenderOnce for ListRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let inks = self.inks(&scheme);
        let selected = self.state.is_selected();
        let highlighted = self.state == RowState::Highlighted;
        let state_word = self.state.selector_word();
        let ring = self.focus_ring(&scheme);
        let microphone_off = self.is_microphone_off().then(|| {
            let selector = format!("list-row {} mic-off", self.name);
            div()
                .debug_selector(move || selector)
                .flex_none()
                .size(ICON_SM)
                .child(Icon::new(IconName::MicOff).size(ICON_SM).text_color(scheme.ink_muted))
        });
        let on_secondary_click = self.on_secondary_click;
        let on_click = self.on_click.filter(|_| self.state != RowState::Muted);
        let pressable = on_click.is_some();
        let (row_name, content_name, text_name) = (self.name.clone(), self.name.clone(), self.name.clone());
        let lead: Option<AnyElement> = match self.lead {
            Lead::None => None,
            Lead::Icon(name) => Some(Icon::new(name).size(ICON_SM).text_color(inks.icon).into_any_element()),
            Lead::Avatar(avatar) => Some(avatar.size(AvatarSize::Xs).into_any_element()),
            Lead::Blank => Some(div().flex_none().w(AvatarSize::Xs.side()).into_any_element()),
        };

        // gpui-component's item draws the hover and selected fills from the
        // theme (`Theme::wear_list_fills`) and takes no hover or press while
        // disabled: a muted row, and a label row with nothing to run. It
        // draws no selected fill while disabled, so a selected row stays
        // enabled; a selected item takes no hover fill, and with nothing to
        // run it takes no press.
        let row = ListItem::new(self.id)
            .debug_selector(move || format!("list-row {row_name}"))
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
            .when(highlighted, |row| row.bg(scheme.surface_sunken))
            .when_some(ring, |row, ring| row.shadow(vec![ring]))
            .when(pressable, gpui::Styled::cursor_pointer)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .w_full()
                    .min_w_0()
                    // The row's content carries its state for tests:
                    // `list-row {name} highlighted`, `list-row {name}
                    // selected` or `list-row {name} muted`.
                    .when_some(state_word, |content, word| {
                        content.debug_selector(move || format!("list-row {content_name} {word}"))
                    })
                    .children(lead)
                    .child(
                        TextStyle::Body
                            .apply(div())
                            .debug_selector(move || format!("list-row {text_name} text"))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(inks.name)
                            .when(selected, |name| name.font_weight(FontWeight::SEMIBOLD))
                            .child(self.name),
                    )
                    .children(microphone_off)
                    .children(self.end),
            )
            .when_some(on_click, |row, handler| row.on_click(handler));
        // gpui-component's item takes no mouse press while disabled, as a
        // muted row is, so the right-click is taken around it.
        match on_secondary_click {
            Some(handler) => div()
                .flex_none()
                .w_full()
                .min_w_0()
                .on_mouse_down(MouseButton::Right, move |_, window, cx| handler(window, cx))
                .child(row)
                .into_any_element(),
            None => row.into_any_element(),
        }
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
        let name = self.label.clone();
        TextStyle::Eyebrow
            .apply(div())
            .debug_selector(move || format!("list-section {name}"))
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
    use gpui_component::ActiveTheme as _;

    use super::*;
    use crate::test_support::{bounds, themed_window};
    use crate::ui::avatar::VoiceMark;
    use crate::ui::theme::Theme;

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
    fn a_row_shows_its_name(cx: &mut TestAppContext) {
        let cx = open(cx, Rc::default());
        let row = cx.debug_bounds("list-row random").unwrap();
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

    /// The people under a voice channel: one speaking, one muted, one
    /// quiet, each a nested muted row counting its right-clicks.
    struct InCall {
        /// How many right-clicks the rows took.
        clicks: Rc<Cell<u32>>,
    }

    impl Render for InCall {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let person = |name: &'static str, avatar: Avatar| {
                let clicks = Rc::clone(&self.clicks);
                ListRow::new(name, name)
                    .lead(Lead::Avatar(avatar))
                    .nested()
                    .state(RowState::Muted)
                    .on_secondary_click(move |_, _| clicks.set(clicks.get().saturating_add(1)))
            };
            div()
                .flex()
                .flex_col()
                .w(COLUMN)
                .child(person(
                    "Myra",
                    Avatar::person("@myra:x", "Myra").voice(VoiceMark::Speaking(40)),
                ))
                .child(person(
                    "Juno",
                    Avatar::person("@juno:x", "Juno").voice(VoiceMark::Muted),
                ))
                .child(person("Odo", Avatar::person("@odo:x", "Odo")))
        }
    }

    /// Opens the people in a call; `clicks` counts their right-clicks.
    fn open_call(cx: &mut TestAppContext, clicks: Rc<Cell<u32>>) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| InCall { clicks });
        cx.run_until_parked();
        cx
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn a_muted_row_ends_in_mic_off(cx: &mut TestAppContext) {
        let cx = open_call(cx, Rc::default());
        let (row, icon) = (bounds(cx, "list-row Juno"), bounds(cx, "list-row Juno mic-off"));

        assert_eq!(icon.size.width, ICON_SM);
        assert_eq!(icon.right(), row.right() - SPACE_2);
        assert!(icon.left() >= bounds(cx, "list-row Juno text").right());
        assert!(cx.debug_bounds("list-row Myra mic-off").is_none());
        assert!(cx.debug_bounds("list-row Odo mic-off").is_none());
    }

    #[gpui::test]
    fn a_speaking_persons_avatar_is_ringed_in_the_row(cx: &mut TestAppContext) {
        let cx = open_call(cx, Rc::default());

        assert!(cx.debug_bounds("avatar @myra:x ring").is_some());
        assert!(cx.debug_bounds("avatar @odo:x ring").is_none());
    }

    #[test]
    fn a_speaking_persons_name_is_in_ink_on_a_muted_row() {
        let scheme = Theme::matcha().light;
        let row = |avatar: Avatar| {
            ListRow::new("row", "Myra")
                .lead(Lead::Avatar(avatar))
                .state(RowState::Muted)
        };
        let person = || Avatar::person("@myra:x", "Myra");

        assert_eq!(
            row(person().voice(VoiceMark::Speaking(1))).inks(&scheme).name,
            scheme.ink
        );
        assert_eq!(row(person()).inks(&scheme).name, scheme.ink_muted);
        assert_eq!(
            row(person().voice(VoiceMark::Muted)).inks(&scheme).name,
            scheme.ink_muted
        );
    }

    #[gpui::test]
    fn a_right_click_on_a_muted_row_runs_its_handler_and_a_left_click_runs_nothing(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let cx = open_call(cx, Rc::clone(&clicks));
        let row = bounds(cx, "list-row Odo").center();

        cx.simulate_click(row, Modifiers::none());
        assert_eq!(clicks.get(), 0);
        cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::none());
        assert_eq!(clicks.get(), 1);
    }

    /// One row in a column, in the state given.
    struct RowIn(RowState);

    impl Render for RowIn {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .w(COLUMN)
                .child(ListRow::new("design", "design").state(self.0))
        }
    }

    #[gpui::test]
    fn a_focused_row_is_filled_as_selected(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| RowIn(RowState::Focused));
        cx.run_until_parked();
        let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
        assert!(is_filled(cx, "list-row design", scheme.neutral_soft));
        assert!(cx.debug_bounds("list-row design selected").is_some());
    }

    #[gpui::test]
    fn a_highlighted_row_is_filled_as_hovered_and_ringed(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| RowIn(RowState::Highlighted));
        cx.run_until_parked();
        let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
        let hover = cx.update(|_, cx| cx.theme().tokens.list_hover.color);
        assert!(is_filled(cx, "list-row design", hover));
        assert!(cx.debug_bounds("list-row design highlighted").is_some());
        assert!(cx.debug_bounds("list-row design selected").is_none());
        let ring = ListRow::new("design", "design")
            .state(RowState::Highlighted)
            .focus_ring(&scheme)
            .map(|ring| (ring.color, ring.spread_radius, ring.inset));
        assert_eq!(ring, Some((scheme.focus, LINE_FOCUS, true)));
    }
}
