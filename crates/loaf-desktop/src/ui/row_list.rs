//! A scrolling list of sections and rows: the channel column's list. Rows
//! are virtualised by gpui-component's `v_virtual_list`, scrolled with its
//! scrollbar, and moved through and opened with the up, down and Enter keys
//! gpui-component binds for lists. What it draws is Loaf's `ListRow` and
//! `ListSection`.

use alloc::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, RenderOnce, ScrollStrategy, SharedString, Size, Styled as _, Window, div, px,
    size,
};
use gpui_base::actions::{Confirm, SelectDown, SelectUp};
use gpui_component::scroll::Scrollbar;
use gpui_component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit_assets::IconName;

use crate::ui::button::Size as ControlSize;
use crate::ui::icon_button::IconButton;
use crate::ui::list_row::{Lead, ListRow, ListSection, RowState};
use crate::ui::popover::Anchoring;
use crate::ui::theme::{CONTROL_SM, SPACE_2};

/// The key context gpui-component binds the up, down and Enter keys in.
const KEY_CONTEXT: &str = "List";

/// One thing in the list, in the order it shows.
#[derive(Clone)]
pub enum ListEntry {
    /// A section header over the rows after it.
    Section(SharedString),
    /// A row that a click or Enter opens, unless it is an unjoined channel
    /// ([`RowSpec::unjoined`]).
    Row(RowSpec),
    /// A row drawn like the others that nothing opens.
    Label {
        /// Identifies the row across updates.
        key: SharedString,
        /// The name it shows.
        name: SharedString,
        /// What leads the name.
        lead: Lead,
        /// Where it sits among the rows.
        place: LabelPlace,
    },
}

/// Where a label sits among the rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelPlace {
    /// Over the rows after it, drawn like a row.
    Over,
    /// Under the row above it: muted and indented.
    Under,
}

/// What a row shows that a click or Enter opens, unless it is an
/// unjoined channel ([`RowSpec::unjoined`]).
#[derive(Clone)]
pub struct RowSpec {
    /// Identifies the row across updates; the selection and the highlight
    /// are kept by it.
    key: SharedString,
    /// The name it shows.
    name: SharedString,
    /// What leads the name.
    lead: Lead,
    /// Where it sits under the rows above.
    place: RowPlace,
    /// Whether it can be opened from here.
    access: RowAccess,
}

impl ListEntry {
    /// The key of a row; a section has none.
    const fn key(&self) -> Option<&SharedString> {
        match self {
            Self::Section(_) => None,
            Self::Row(spec) => Some(&spec.key),
            Self::Label {
                key,
                name: _,
                lead: _,
                nested: _,
            } => Some(key),
        }
    }
}

impl RowSpec {
    /// An openable row keyed `key` and named `name`, at the list's edge
    /// with nothing leading it.
    pub fn new(key: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            lead: Lead::None,
            place: RowPlace::Edge,
            access: RowAccess::Open,
        }
    }

    /// Sets what leads the name.
    #[must_use]
    pub fn lead(mut self, lead: Lead) -> Self {
        self.lead = lead;
        self
    }

    /// Indents it under the row above.
    #[must_use]
    pub const fn nested(mut self) -> Self {
        self.place = RowPlace::Nested;
        self
    }

    /// Makes it a channel not joined yet: muted, never highlighted or
    /// opened, with a disabled join plus at its end whose tooltip is
    /// `join_label`.
    #[must_use]
    pub fn unjoined(mut self, join_label: impl Into<SharedString>) -> Self {
        self.access = RowAccess::Unjoined {
            join_label: join_label.into(),
        };
        self
    }

    /// What identifies the row across updates.
    #[must_use]
    pub const fn key(&self) -> &SharedString {
        &self.key
    }

    /// The name it shows.
    #[must_use]
    pub const fn name(&self) -> &SharedString {
        &self.name
    }

    /// What leads the name.
    #[must_use]
    pub const fn leading(&self) -> &Lead {
        &self.lead
    }

    /// Whether it is indented under the row above.
    #[must_use]
    pub const fn is_nested(&self) -> bool {
        matches!(self.place, RowPlace::Nested)
    }

    /// Whether the keys stop at it, and a click or Enter opens it.
    #[must_use]
    pub const fn is_pickable(&self) -> bool {
        matches!(self.access, RowAccess::Open)
    }

    /// The join plus's tooltip; `None` for a row that can be opened.
    #[must_use]
    pub const fn join_label(&self) -> Option<&SharedString> {
        match &self.access {
            RowAccess::Open => None,
            RowAccess::Unjoined { join_label } => Some(join_label),
        }
    }
}

/// Where a row sits under the rows above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowPlace {
    /// At the list's edge.
    Edge,
    /// Indented under the row above.
    Nested,
}

/// Whether a row can be opened from here, and what its end shows when not.
#[derive(Clone)]
enum RowAccess {
    /// Openable: a click or Enter opens it, and nothing sits at its end.
    Open,
    /// A channel not joined yet: muted, never highlighted or opened, with a
    /// disabled join plus at its end.
    Unjoined {
        /// The plus's tooltip: what it says it does.
        join_label: SharedString,
    },
}

/// Which way a key moves the highlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Toward the top.
    Up,
    /// Toward the bottom.
    Down,
}

/// How the list's focus shows on its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusLook {
    /// The focus is elsewhere: nothing shows it.
    Away,
    /// The list has the focus and the mouse was used last: only the
    /// highlight shows it.
    Mouse,
    /// The list has the focus and the keyboard was used last: the row the
    /// keys are at has the focus ring.
    Keyboard,
}

/// The rows a list shows, which one is open, which one the keys are at, its
/// focus and its scroll.
pub struct RowListState {
    /// What the list shows, in order.
    entries: Vec<ListEntry>,
    /// Each entry's height, as the virtual list lays them out.
    #[expect(
        clippy::rc_buffer,
        reason = "gpui-component's v_virtual_list takes its sizes as an Rc<Vec<_>>"
    )]
    sizes: Rc<Vec<Size<Pixels>>>,
    /// The key of the open row.
    selected: Option<SharedString>,
    /// The key of the row the up and down keys moved to since a row was
    /// last opened; `None` leaves the keys at the open row.
    highlighted: Option<SharedString>,
    /// Where the up, down and Enter keys land.
    focus: FocusHandle,
    /// How far it is scrolled.
    scroll: VirtualListScrollHandle,
    /// The room under the last row once scrolled to the end, for what
    /// floats over the list's foot.
    room_below: Pixels,
    /// The key of the entry something floats by, and what anchors it
    /// there.
    anchored: Option<(SharedString, Anchoring)>,
}

/// The opening of a row by a click or Enter, whether or not it was open already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowOpening {
    /// The key of the row.
    pub key: SharedString,
}

impl EventEmitter<RowOpening> for RowListState {}

/// A right-click on a row that nothing opens: a person under a voice
/// channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelSecondaryClick {
    /// The key of the row.
    pub key: SharedString,
}

impl EventEmitter<LabelSecondaryClick> for RowListState {}

impl RowListState {
    /// An empty list with nothing open or highlighted.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            entries: Vec::new(),
            sizes: Rc::default(),
            selected: None,
            highlighted: None,
            focus: cx.focus_handle().tab_stop(true),
            scroll: VirtualListScrollHandle::new(),
            room_below: SPACE_2,
            anchored: None,
        }
    }

    /// Makes the entry keyed `key` the anchor of what `anchoring` floats
    /// by it.
    pub fn anchor(&mut self, key: SharedString, anchoring: Anchoring, cx: &mut Context<Self>) {
        self.anchored = Some((key, anchoring));
        cx.notify();
    }

    /// Leaves nothing floating by an entry.
    pub fn clear_anchor(&mut self, cx: &mut Context<Self>) {
        if self.anchored.take().is_some() {
            cx.notify();
        }
    }

    /// Leaves `room` under the last row once scrolled to the end, for
    /// something that floats over the list's foot; rows still scroll under
    /// it. `space-2` until set. A list scrolled to its end stays at its
    /// end, so its last row clears what floats there. Redraws only when
    /// `room` changes.
    pub fn set_room_below(&mut self, room: Pixels, cx: &mut Context<Self>) {
        if self.room_below != room {
            if self.is_at_end() {
                self.scroll.scroll_to_bottom();
            }
            self.room_below = room;
            cx.notify();
        }
    }

    /// Whether it is scrolled as far down as it goes, with somewhere to
    /// scroll. The offset grows negative as it scrolls down.
    fn is_at_end(&self) -> bool {
        let furthest = self.scroll.max_offset().y;
        furthest > px(0.0) && self.scroll.offset().y.abs() >= furthest
    }

    /// Shows `entries`, keeping the selection and the highlight when their
    /// rows are still there and can still be picked.
    pub fn show(&mut self, entries: Vec<ListEntry>, cx: &mut Context<Self>) {
        self.sizes = Rc::new(sizes_of(&entries));
        self.entries = entries;
        self.selected = self.selected.take().filter(|key| self.is_pickable_key(key));
        self.highlighted = self.highlighted.take().filter(|key| self.is_pickable_key(key));
        cx.notify();
    }

    /// Changes the entries it shows in place as `change` does, for a change
    /// that adds, removes and moves none and leaves each one's height.
    pub fn change_entries(&mut self, change: impl FnOnce(&mut [ListEntry]), cx: &mut Context<Self>) {
        change(&mut self.entries);
        cx.notify();
    }

    /// Whether `key` is a pickable row's.
    fn is_pickable_key(&self, key: &SharedString) -> bool {
        self.pickable_position(key).is_some()
    }

    /// The key of the open row.
    #[must_use]
    pub const fn selection(&self) -> Option<&SharedString> {
        self.selected.as_ref()
    }

    /// Leaves nothing open or highlighted.
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.highlighted = None;
        cx.notify();
    }

    /// Opens the row `key`: it is the selection, the keys are at it, and
    /// [`RowOpening`] is emitted. A click and Enter both open a row here.
    fn open(&mut self, key: SharedString, cx: &mut Context<Self>) {
        self.selected = Some(key.clone());
        self.highlighted = None;
        cx.emit(RowOpening { key });
        cx.notify();
    }

    /// The key of the row the keys are at: the highlighted row, or the open
    /// one with nothing highlighted.
    fn key_position(&self) -> Option<&SharedString> {
        self.highlighted.as_ref().or(self.selected.as_ref())
    }

    /// The pickable rows, top to bottom, as their entry index and key.
    fn pickable_rows(&self) -> impl DoubleEndedIterator<Item = (usize, &SharedString)> + Clone {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match entry {
                ListEntry::Row(row) if row.is_pickable() => Some((index, &row.key)),
                ListEntry::Row(_)
                | ListEntry::Section(_)
                | ListEntry::Label {
                    key: _,
                    name: _,
                    lead: _,
                    place: _,
                } => None,
            })
    }

    /// Where `key` is among the pickable rows.
    fn pickable_position(&self, key: &SharedString) -> Option<usize> {
        self.pickable_rows().position(|(_, pickable)| pickable == key)
    }

    /// Moves the highlight one pickable row by `step`, stopping at the ends,
    /// and scrolls it into view.
    fn move_highlight(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some((index, key)) = self.step_target(step) {
            self.scroll.scroll_to_item(index, ScrollStrategy::Top);
            self.highlighted = Some(key);
            cx.notify();
        }
    }

    /// The pickable row one `step` from the one the keys are at, as its entry
    /// index and key: that row itself at an end, the first or last pickable
    /// row when the keys are at none; `None` when no row can be picked.
    fn step_target(&self, step: Step) -> Option<(usize, SharedString)> {
        let target = match step {
            Step::Down => self.row_after_keys(self.pickable_rows()),
            Step::Up => self.row_after_keys(self.pickable_rows().rev()),
        };
        target.map(|(index, key)| (index, key.clone()))
    }

    /// The row after the one the keys are at in `rows`, which a step walks
    /// in its own direction: that row itself when it is the last, the first
    /// row when the keys are at none of them.
    fn row_after_keys<'rows>(
        &self,
        mut rows: impl Iterator<Item = (usize, &'rows SharedString)> + Clone,
    ) -> Option<(usize, &'rows SharedString)> {
        let first = rows.clone().next();
        let at_keys = rows.find(|&(_, key)| Some(key) == self.key_position());
        match at_keys {
            Some(at_keys) => rows.next().or(Some(at_keys)),
            None => first,
        }
    }

    /// Highlights the pickable row above the one the keys are at.
    fn highlight_up(&mut self, _: &SelectUp, _window: &mut Window, cx: &mut Context<Self>) {
        self.move_highlight(Step::Up, cx);
    }

    /// Highlights the pickable row below the one the keys are at.
    fn highlight_down(&mut self, _: &SelectDown, _window: &mut Window, cx: &mut Context<Self>) {
        self.move_highlight(Step::Down, cx);
    }

    /// Opens the row the keys are at; does nothing when they are at none.
    fn open_at_keys(&mut self, _: &Confirm, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.key_position().cloned() {
            self.open(key, cx);
        }
    }

    /// How the list's focus shows on its rows now.
    fn focus_look(&self, window: &Window) -> FocusLook {
        if !self.focus.is_focused(window) {
            FocusLook::Away
        } else if window.last_input_was_keyboard() {
            FocusLook::Keyboard
        } else {
            FocusLook::Mouse
        }
    }

    /// The entry at `index` as it draws while the list's focus shows as
    /// `focus`.
    fn draw_entry(
        &self,
        index: usize,
        focus: FocusLook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entry = self.entries.get(index)?;
        let drawn = self.draw_plain_entry(index, entry, focus, cx);
        let anchoring = self
            .anchored
            .as_ref()
            .filter(|(key, _)| entry.key() == Some(key))
            .map(|(_, anchoring)| Rc::clone(anchoring));
        Some(match anchoring {
            Some(anchoring) => anchoring(drawn, window, cx),
            None => drawn,
        })
    }

    /// `entry`, the one at `index`, as it draws with nothing floating by
    /// it.
    fn draw_plain_entry(
        &self,
        index: usize,
        entry: &ListEntry,
        focus: FocusLook,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match entry {
            ListEntry::Section(label) => ListSection::new(label.clone()).first(index == 0).into_any_element(),
            ListEntry::Row(spec) => self.draw_row(spec, focus, cx).into_any_element(),
            ListEntry::Label {
                key,
                name,
                lead,
                nested,
            } => {
                let (clicked, list) = (key.clone(), cx.entity());
                let row = ListRow::new(key.clone(), name.clone())
                    .lead(lead.clone())
                    .on_secondary_click(move |_, cx| {
                        list.update(cx, |_, cx| cx.emit(LabelSecondaryClick { key: clicked.clone() }));
                    });
                let row = if *nested {
                    row.nested().state(RowState::Muted)
                } else {
                    row
                };
                row.into_any_element()
            }
        }
    }

    /// The state `spec`'s row draws in while the list's focus shows as
    /// `focus`: muted when it can't be opened, selected when it is open,
    /// with the ring when the keyboard is at it, and highlighted when the
    /// keys are at it and it isn't open.
    fn row_state(&self, spec: &RowSpec, focus: FocusLook) -> RowState {
        let is_open = self.selected.as_ref() == Some(&spec.key);
        let is_at_keys = self.key_position() == Some(&spec.key);
        if !spec.is_pickable() {
            RowState::Muted
        } else if is_open && is_at_keys && focus == FocusLook::Keyboard {
            RowState::Focused
        } else if is_open {
            RowState::Selected
        } else if is_at_keys && focus != FocusLook::Away {
            RowState::Highlighted
        } else {
            RowState::Plain
        }
    }

    /// `spec` as a row; clicking it opens it and focuses the list.
    fn draw_row(&self, spec: &RowSpec, focus: FocusLook, cx: &mut Context<Self>) -> ListRow {
        let mut row = ListRow::new(spec.key.clone(), spec.name.clone())
            .lead(spec.lead.clone())
            .state(self.row_state(spec, focus));
        if spec.is_nested() {
            row = row.nested();
        }
        if let RowAccess::Unjoined { join_label } = &spec.access {
            let id = SharedString::from(format!("{} join", spec.key));
            row = row.end(
                IconButton::new(id, IconName::Plus, join_label.clone())
                    .size(ControlSize::Sm)
                    .disabled(true),
            );
        }
        if spec.is_pickable() {
            let key = spec.key.clone();
            row = row.on_click(cx.listener(move |state, _, window, cx| {
                state.open(key.clone(), cx);
                window.focus(&state.focus, cx);
            }));
        }
        row
    }
}

/// Each of `entries`' sizes as the virtual list lays them out: its height,
/// with the width left to the list.
fn sizes_of(entries: &[ListEntry]) -> Vec<Size<Pixels>> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| size(px(0.0), entry_height(index, entry)))
        .collect()
}

/// How tall the entry at `index` is.
fn entry_height(index: usize, entry: &ListEntry) -> Pixels {
    match entry {
        ListEntry::Section(_) => ListSection::height(index == 0),
        ListEntry::Row(_)
        | ListEntry::Label {
            key: _,
            name: _,
            lead: _,
            place: _,
        } => CONTROL_SM,
    }
}

impl Render for RowListState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus_look(window);
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::highlight_up))
            .on_action(cx.listener(Self::highlight_down))
            .on_action(cx.listener(Self::open_at_keys))
            .relative()
            .size_full()
            .child(
                v_virtual_list(
                    cx.entity(),
                    "row-list",
                    Rc::clone(&self.sizes),
                    move |state: &mut Self, range, window, cx| {
                        range
                            .filter_map(|index| state.draw_entry(index, focus, window, cx))
                            .collect::<Vec<_>>()
                    },
                )
                .track_scroll(&self.scroll)
                .p(SPACE_2)
                .pb(self.room_below),
            )
            .child(Scrollbar::vertical(&self.scroll).viewport_from_layout())
    }
}

/// The list over `state`; the selection and the highlight are read from the state.
#[derive(IntoElement)]
pub struct RowList {
    /// The rows, the selection, the highlight, the focus and the scroll.
    state: Entity<RowListState>,
}

impl RowList {
    /// The list `state` holds.
    #[must_use]
    pub fn new(state: &Entity<RowListState>) -> Self {
        Self { state: state.clone() }
    }
}

impl RenderOnce for RowList {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div().size_full().min_h_0().child(self.state)
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::{Cell, RefCell};

    use gpui::{
        AppContext as _, Context, Entity, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext, Window,
        WindowAppearance,
    };

    use super::*;
    use crate::test_support::{bounds, themed_window};
    use crate::ui::avatar::Avatar;

    /// A column holding one list.
    struct Column {
        list: Entity<RowListState>,
    }

    impl Render for Column {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .debug_selector(|| "column".into())
                .w(px(240.0))
                .h(px(400.0))
                .child(RowList::new(&self.list))
        }
    }

    /// A joined channel named `name`, as a row.
    fn joined(name: &str) -> RowSpec {
        RowSpec::new(format!("!{name}:x"), name.to_owned()).lead(Lead::Icon(IconName::Hash))
    }

    /// A joined channel named `name`.
    fn channel(name: &str) -> ListEntry {
        ListEntry::Row(joined(name))
    }

    /// A channel named `name` not joined yet.
    fn unjoined(name: &str) -> ListEntry {
        ListEntry::Row(joined(name).unjoined("join"))
    }

    /// A label row: a person over their rooms.
    fn person(name: &str) -> ListEntry {
        ListEntry::Label {
            key: format!("!{name}:x").into(),
            name: SharedString::from(name.to_owned()),
            lead: Lead::None,
            place: LabelPlace::Over,
        }
    }

    /// A section labelled `label`.
    fn section(label: &str) -> ListEntry {
        ListEntry::Section(SharedString::from(label.to_owned()))
    }

    /// Opens a list showing `entries`, in light.
    fn open(cx: &mut TestAppContext, entries: Vec<ListEntry>) -> (Entity<RowListState>, &mut VisualTestContext) {
        let (column, cx) = themed_window(cx, WindowAppearance::Light, |_, cx| Column {
            list: cx.new(RowListState::new),
        });
        let list = column.read_with(cx, |column, _| column.list.clone());
        list.update(cx, |list, cx| list.show(entries, cx));
        cx.run_until_parked();
        (list, cx)
    }

    /// The usual entries: a channel, then a section with a person, an
    /// unjoined channel and a joined one.
    fn usual() -> Vec<ListEntry> {
        vec![
            channel("general"),
            section("Projects"),
            person("Adalind"),
            unjoined("infra"),
            channel("design"),
        ]
    }

    /// Clicks the middle of what carries `selector`.
    fn click(cx: &mut VisualTestContext, selector: &str) {
        let center = bounds(cx, selector).center();
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_right_click_on_a_label_row_is_reported_by_its_key(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&clicked);
        let _events = cx.update(|_, cx| {
            cx.subscribe(&list, move |_, event: &LabelSecondaryClick, _| {
                seen.borrow_mut().push(event.key.clone());
            })
        });
        let (person, channel) = (
            bounds(cx, "list-row Adalind").center(),
            bounds(cx, "list-row design").center(),
        );

        for row in [channel, person] {
            cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
            cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::none());
        }
        cx.run_until_parked();

        assert_eq!(*clicked.borrow(), ["!Adalind:x"]);
    }

    #[gpui::test]
    fn the_anchored_entry_is_wrapped_where_it_stands(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        let row = bounds(cx, "list-row Adalind");
        let anchoring: Anchoring = Rc::new(|row, _, _| {
            div()
                .debug_selector(|| "anchor".to_owned())
                .child(row)
                .into_any_element()
        });

        list.update(cx, |list, cx| list.anchor("!Adalind:x".into(), anchoring, cx));
        cx.run_until_parked();
        assert_eq!(bounds(cx, "anchor"), row);

        list.update(cx, RowListState::clear_anchor);
        cx.run_until_parked();
        assert!(cx.debug_bounds("anchor").is_none());
        assert_eq!(bounds(cx, "list-row Adalind"), row);
    }

    /// The selected row's key.
    fn selection(list: &Entity<RowListState>, cx: &mut VisualTestContext) -> Option<String> {
        list.read_with(cx, |list, _| list.selection().map(ToString::to_string))
    }

    #[gpui::test]
    fn sections_and_rows_draw_in_order(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, usual());
        let tops: Vec<Pixels> = [
            "list-row general",
            "list-section Projects",
            "list-row Adalind",
            "list-row infra",
            "list-row design",
        ]
        .into_iter()
        .map(|selector| bounds(cx, selector).top())
        .collect();
        assert!(tops.is_sorted(), "{tops:?}");
        assert!(tops.windows(2).all(|pair| pair.first() != pair.get(1)), "{tops:?}");
    }

    #[gpui::test]
    fn clicking_a_row_selects_it(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        click(cx, "list-row general");
        assert_eq!(selection(&list, cx).as_deref(), Some("!general:x"));
        assert!(cx.debug_bounds("list-row general selected").is_some());
    }

    #[gpui::test]
    fn a_muted_row_or_a_label_cant_be_selected(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        click(cx, "list-row infra");
        click(cx, "list-row Adalind");
        assert_eq!(selection(&list, cx), None);
        assert!(cx.debug_bounds("list-row infra selected").is_none());
        assert!(cx.debug_bounds("list-row Adalind selected").is_none());
        assert!(cx.debug_bounds("list-row Adalind muted").is_none());
    }

    /// Gives the list the keyboard's focus with nothing clicked.
    fn focus(list: &Entity<RowListState>, cx: &mut VisualTestContext) {
        let focus = list.read_with(cx, |list, _| list.focus.clone());
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn down_and_up_move_the_highlight_and_open_nothing(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        focus(&list, cx);
        cx.simulate_keystrokes("down down");
        assert_eq!(selection(&list, cx), None);
        assert!(cx.debug_bounds("list-row design highlighted").is_some());
        assert!(cx.debug_bounds("list-row general highlighted").is_none());
        cx.simulate_keystrokes("up");
        assert_eq!(selection(&list, cx), None);
        assert!(cx.debug_bounds("list-row general highlighted").is_some());
        assert!(cx.debug_bounds("list-row design highlighted").is_none());
    }

    #[gpui::test]
    fn the_highlight_starts_from_the_open_row_and_leaves_it_open(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        click(cx, "list-row general");
        cx.simulate_keystrokes("down");
        assert_eq!(selection(&list, cx).as_deref(), Some("!general:x"));
        assert!(cx.debug_bounds("list-row general selected").is_some());
        assert!(cx.debug_bounds("list-row design highlighted").is_some());
    }

    #[gpui::test]
    fn enter_opens_the_highlighted_row(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        focus(&list, cx);
        cx.simulate_keystrokes("down");
        assert_eq!(selection(&list, cx), None);
        cx.simulate_keystrokes("enter");
        assert_eq!(selection(&list, cx).as_deref(), Some("!general:x"));
        assert!(cx.debug_bounds("list-row general selected").is_some());
    }

    #[gpui::test]
    fn enter_with_nothing_highlighted_opens_nothing(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        focus(&list, cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(selection(&list, cx), None);
        cx.simulate_keystrokes("down enter");
        assert_eq!(selection(&list, cx).as_deref(), Some("!general:x"));
    }

    #[gpui::test]
    fn a_click_and_enter_open_a_row_the_same_way(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        let notified = Rc::new(Cell::new(0_u32));
        let count = Rc::clone(&notified);
        cx.update(|_, cx| cx.observe(&list, move |_, _| count.set(count.get().saturating_add(1))))
            .detach();

        click(cx, "list-row general");
        assert_eq!(selection(&list, cx).as_deref(), Some("!general:x"));
        assert_eq!(notified.get(), 1);

        list.update(cx, RowListState::clear_selection);
        cx.simulate_keystrokes("down");
        assert_eq!(selection(&list, cx), None);
        notified.set(0);
        cx.simulate_keystrokes("enter");
        assert_eq!(selection(&list, cx).as_deref(), Some("!general:x"));
        assert_eq!(notified.get(), 1);
    }

    #[gpui::test]
    fn a_highlighted_row_that_goes_is_highlighted_no_more(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        focus(&list, cx);
        cx.simulate_keystrokes("down down");
        assert!(cx.debug_bounds("list-row design highlighted").is_some());
        list.update(cx, |list, cx| list.show(vec![channel("general")], cx));
        cx.simulate_keystrokes("enter");
        assert_eq!(selection(&list, cx), None);
        list.update(cx, |list, cx| list.show(usual(), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("list-row design highlighted").is_none());
    }

    /// Moves `list`'s highlight by `step` and returns the highlighted row's key.
    fn step(list: &Entity<RowListState>, step: Step, cx: &mut VisualTestContext) -> Option<String> {
        list.update(cx, |list, cx| {
            list.move_highlight(step, cx);
            list.highlighted.as_ref().map(ToString::to_string)
        })
    }

    #[gpui::test]
    fn a_step_with_nothing_highlighted_starts_at_that_end(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        assert_eq!(step(&list, Step::Down, cx).as_deref(), Some("!general:x"));
        list.update(cx, RowListState::clear_selection);
        assert_eq!(step(&list, Step::Up, cx).as_deref(), Some("!design:x"));
    }

    #[gpui::test]
    fn a_step_past_either_end_stays_on_the_end_row(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        assert_eq!(step(&list, Step::Up, cx).as_deref(), Some("!design:x"));
        assert_eq!(step(&list, Step::Down, cx).as_deref(), Some("!design:x"));
        assert_eq!(step(&list, Step::Up, cx).as_deref(), Some("!general:x"));
        assert_eq!(step(&list, Step::Up, cx).as_deref(), Some("!general:x"));
    }

    #[gpui::test]
    fn no_step_highlights_in_a_list_with_nothing_to_pick(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, vec![section("Projects"), person("Adalind"), unjoined("infra")]);
        assert_eq!(step(&list, Step::Down, cx), None);
        assert_eq!(step(&list, Step::Up, cx), None);
    }

    #[gpui::test]
    fn showing_new_entries_keeps_a_selection_that_is_still_there(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, usual());
        click(cx, "list-row general");
        list.update(cx, |list, cx| list.show(vec![channel("new"), channel("general")], cx));
        cx.run_until_parked();
        assert_eq!(selection(&list, cx).as_deref(), Some("!general:x"));
        list.update(cx, |list, cx| list.show(vec![channel("new")], cx));
        cx.run_until_parked();
        assert_eq!(selection(&list, cx), None);
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "two pixel positions in a small window")]
    fn the_last_row_leaves_the_room_asked_for_below_it(cx: &mut TestAppContext) {
        let rows = (0_u32..100).map(|number| channel(&format!("row {number}"))).collect();
        let (list, cx) = open(cx, rows);
        list.update(cx, |list, cx| {
            list.set_room_below(px(80.0), cx);
            list.scroll.scroll_to_item(99, ScrollStrategy::Top);
        });
        cx.run_until_parked();
        list.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let room = bounds(cx, "column").bottom() - bounds(cx, "list-row row 99").bottom();
        assert_eq!(room, px(80.0));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "two pixel positions in a small window")]
    fn a_list_at_its_end_stays_there_as_the_room_grows(cx: &mut TestAppContext) {
        let rows = (0_u32..100).map(|number| channel(&format!("row {number}"))).collect();
        let (list, cx) = open(cx, rows);
        list.update(cx, |list, cx| {
            list.scroll.scroll_to_item(99, ScrollStrategy::Top);
            cx.notify();
        });
        cx.run_until_parked();
        list.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();

        list.update(cx, |list, cx| list.set_room_below(px(80.0), cx));
        cx.run_until_parked();
        let room = bounds(cx, "column").bottom() - bounds(cx, "list-row row 99").bottom();
        assert_eq!(room, px(80.0));
    }

    #[gpui::test]
    fn a_list_scrolled_elsewhere_stays_put_as_the_room_grows(cx: &mut TestAppContext) {
        let rows = (0_u32..100).map(|number| channel(&format!("row {number}"))).collect();
        let (list, cx) = open(cx, rows);
        let top = bounds(cx, "list-row row 0");
        list.update(cx, |list, cx| list.set_room_below(px(80.0), cx));
        cx.run_until_parked();
        assert_eq!(bounds(cx, "list-row row 0"), top);
    }

    #[gpui::test]
    fn a_thousand_rows_draw_only_what_fits(cx: &mut TestAppContext) {
        let rows = (0_u32..1000).map(|number| channel(&format!("row {number}"))).collect();
        let (list, cx) = open(cx, rows);
        assert!(cx.debug_bounds("list-row row 0").is_some());
        assert!(cx.debug_bounds("list-row row 900").is_none());
        list.update(cx, |list, cx| {
            list.scroll.scroll_to_item(900, ScrollStrategy::Top);
            cx.notify();
        });
        cx.run_until_parked();
        list.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(cx.debug_bounds("list-row row 900").is_some());
        assert!(cx.debug_bounds("list-row row 0").is_none());
    }

    /// A person in the call of the channel above, as a nested entry led by
    /// their avatar.
    fn in_call(name: &str) -> ListEntry {
        ListEntry::Label {
            key: format!("@{name}:x").into(),
            name: SharedString::from(name.to_owned()),
            lead: Lead::Avatar(Avatar::person(format!("@{name}:x"), name.to_owned())),
            place: LabelPlace::Under,
        }
    }

    /// A channel, two people in its call, the line counting the rest, and
    /// a channel after them.
    fn with_a_call() -> Vec<ListEntry> {
        vec![
            channel("hangout"),
            in_call("Adalind"),
            in_call("Myra"),
            ListEntry::Label {
                key: "more".into(),
                name: "4 more".into(),
                lead: Lead::Blank,
                place: LabelPlace::Under,
            },
            channel("general"),
        ]
    }

    #[gpui::test]
    fn a_nested_entry_cant_be_selected(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, with_a_call());
        click(cx, "list-row Adalind");
        assert_eq!(selection(&list, cx), None);
        assert!(cx.debug_bounds("list-row Adalind selected").is_none());
        assert!(cx.debug_bounds("list-row Adalind muted").is_some());
    }

    #[gpui::test]
    fn the_keys_step_past_nested_entries(cx: &mut TestAppContext) {
        let (list, cx) = open(cx, with_a_call());
        focus(&list, cx);
        cx.simulate_keystrokes("down down");
        assert!(cx.debug_bounds("list-row general highlighted").is_some());
        cx.simulate_keystrokes("up");
        assert!(cx.debug_bounds("list-row hangout highlighted").is_some());
    }

    #[gpui::test]
    fn a_nested_entry_is_indented_under_its_row(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, with_a_call());
        let channel = bounds(cx, "list-row hangout text");
        let person = bounds(cx, "list-row Adalind text");
        assert!(person.left() > channel.left(), "{channel:?} {person:?}");
        assert!(person.top() > channel.top(), "{channel:?} {person:?}");
    }

    #[gpui::test]
    fn a_blank_lead_starts_the_name_where_an_avatar_would(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, with_a_call());
        let person = bounds(cx, "list-row Adalind text");
        let more = bounds(cx, "list-row 4 more text");
        assert_eq!(more.left(), person.left());
    }
}
