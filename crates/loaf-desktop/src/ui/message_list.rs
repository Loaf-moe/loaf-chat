//! The list a channel's messages scroll in, newest at the bottom. It is
//! gpui-component's `MessageScroller`: rows are drawn only near the
//! viewport, the list stays at its end as rows arrive there, and keeps its
//! place as rows arrive above. Its first row is a slot over the oldest
//! message, for what loads the ones before it, and it reports when it is
//! scrolled to its top.

use alloc::rc::Rc;
use core::cell::Cell;

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, IntoElement, RenderOnce, StyleRefinement,
    Styled as _, Window, div, px,
};
use gpui_component::message_scroller::{MessageScroller, MessageScrollerState};

use crate::ui::theme::SPACE_4;

/// The scroller's rows before the first message: the slot.
const SLOT: usize = 1;

/// What draws the row at an index.
type DrawRow = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
/// What draws the slot over the first row.
type DrawSlot = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One change to the rows a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListChange {
    /// A row arrived at `index`; the rows from there on moved down one.
    Insert {
        /// Where the new row is.
        index: usize,
    },
    /// The row at `index` left; the rows after it moved up one.
    Remove {
        /// Where the row was.
        index: usize,
    },
    /// The row at `index` shows something else.
    Set {
        /// Where the row is.
        index: usize,
    },
    /// The rows were replaced whole by `count` rows.
    Reset {
        /// How many rows there are now.
        count: usize,
    },
}

/// How far a message list is scrolled, and whether it is at its top.
pub struct MessageListState {
    /// The scroller's rows: the slot, then one per message row.
    scroller: Entity<MessageScrollerState>,
    /// Whether the last frame left the slot or the first row at the top
    /// of the viewport.
    top_in_view: bool,
    /// Whether the state is already due to record the frame being drawn.
    recording: Rc<Cell<bool>>,
}

impl MessageListState {
    /// A list with no rows, at its end.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            scroller: cx.new(|cx| MessageScrollerState::new(SLOT, cx)),
            top_in_view: false,
            recording: Rc::default(),
        }
    }

    /// Applies `change` to the rows. A list at its end stays there, and a
    /// list scrolled elsewhere keeps the row at the top of its viewport in
    /// place. A row arriving under the top of a list scrolled to its top,
    /// as an older page does, leaves the row it moved down at the top of
    /// the viewport.
    pub fn apply(&mut self, change: ListChange, cx: &mut Context<Self>) {
        self.scroller.update(cx, |scroller, cx| match change {
            ListChange::Insert { index } => {
                let at = index.saturating_add(SLOT);
                // The scroller keeps the row at the top of the viewport in
                // place, which at the list's top is the slot or the first
                // row: a row arriving under it would push the rest down.
                let under_the_top = at < scroller.item_count()
                    && !scroller.is_following_tail()
                    && scroller.logical_scroll_top().item_ix < at.min(SLOT.saturating_add(1));
                scroller.splice(at..at, 1, cx);
                if under_the_top {
                    scroller.scroll_to_item(at.saturating_add(1), cx);
                }
            }
            ListChange::Remove { index } => {
                let at = index.saturating_add(SLOT);
                scroller.splice(at..at.saturating_add(1), 0, cx);
            }
            ListChange::Set { index } => {
                let at = index.saturating_add(SLOT);
                scroller.remeasure_items(at..at.saturating_add(1), cx);
            }
            ListChange::Reset { count } => scroller.reset(count.saturating_add(SLOT), cx),
        });
    }

    /// Whether the list is scrolled to its top: the slot or the first row
    /// is at the top of the viewport. Observers are notified when this
    /// changes.
    #[must_use]
    pub const fn is_top_in_view(&self) -> bool {
        self.top_in_view
    }

    /// Measures what is over the first row afresh, after it changed, and
    /// brings it into view in a list scrolled to its very top.
    pub fn redraw_above(&mut self, cx: &mut Context<Self>) {
        self.scroller.update(cx, |scroller, cx| {
            scroller.remeasure_items(0..SLOT, cx);
            let top = scroller.logical_scroll_top();
            if !scroller.is_following_tail() && top.item_ix <= SLOT && top.offset_in_item == px(0.0) {
                scroller.scroll_to_item(0, cx);
            }
        });
    }

    /// Records where the frame that just ended left the list scrolled.
    fn record_frame(&mut self, cx: &mut Context<Self>) {
        self.recording.set(false);
        let in_view = self.scroller.read(cx).logical_scroll_top().item_ix <= SLOT;
        if self.top_in_view != in_view {
            self.top_in_view = in_view;
            cx.notify();
        }
    }
}

/// The list over `state`, filling its parent.
#[derive(IntoElement)]
pub struct MessageList {
    /// Names the list among its siblings.
    id: ElementId,
    /// How far it is scrolled.
    state: Entity<MessageListState>,
    /// Draws the row at an index.
    row: DrawRow,
    /// Draws the slot over the first row.
    above: Option<DrawSlot>,
}

impl MessageList {
    /// The list `state` holds, drawing the row at each index with `row`.
    pub fn new(
        id: impl Into<ElementId>,
        state: &Entity<MessageListState>,
        row: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            row: Box::new(row),
            above: None,
        }
    }

    /// Draws `slot` over the first row; it scrolls with the rows.
    #[must_use]
    pub fn above(mut self, slot: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.above = Some(Box::new(slot));
        self
    }
}

impl RenderOnce for MessageList {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (scroller, recording) = {
            let state = self.state.read(cx);
            (state.scroller.clone(), Rc::clone(&state.recording))
        };
        // The wheel and the frame's own layout move the list without
        // telling the state: where the frame left it is recorded once the
        // frame ends, however many times the frame builds the list.
        if !recording.replace(true) {
            let state = self.state.downgrade();
            cx.defer(move |cx| {
                // A list already gone has nothing to record.
                drop(state.update(cx, MessageListState::record_frame));
            });
        }
        let (row, above) = (self.row, self.above);
        MessageScroller::new(self.id, scroller, move |index, window, cx| {
            let Some(row_index) = index.checked_sub(SLOT) else {
                return above
                    .as_ref()
                    .map_or_else(|| div().into_any_element(), |slot| slot(window, cx));
            };
            row(row_index, window, cx)
        })
        .jump_button(false)
        .with_row_style(StyleRefinement::default().px_0().pb_0())
        .with_list_style(StyleRefinement::default().pt(px(0.0)).pb(SPACE_4))
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::RefCell;

    use gpui::{
        InteractiveElement as _, ParentElement as _, Pixels, Render, ScrollDelta, ScrollEvent, TestAppContext,
        VisualTestContext, WindowAppearance, point,
    };

    use super::*;
    use crate::test_support::themed_window;

    /// The viewport's side.
    const VIEWPORT: f32 = 400.0;

    /// A list of numbered rows in a square viewport.
    struct Chat {
        list: Entity<MessageListState>,
        rows: Rc<RefCell<Vec<u16>>>,
        drawn: Rc<RefCell<Vec<usize>>>,
        /// How tall what is over the first row is.
        slot: Rc<Cell<Pixels>>,
    }

    /// How tall the row numbered `number` is: 20, 30 or 40.
    fn height(number: u16) -> Pixels {
        match number.checked_rem(3) {
            Some(1) => px(30.0),
            Some(2) => px(40.0),
            Some(_) | None => px(20.0),
        }
    }

    impl Render for Chat {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let rows = Rc::clone(&self.rows);
            let drawn = Rc::clone(&self.drawn);
            let slot = Rc::clone(&self.slot);
            div().w(px(VIEWPORT)).h(px(VIEWPORT)).child(
                MessageList::new("chat", &self.list, move |index, _, _| {
                    drawn.borrow_mut().push(index);
                    let number = rows.borrow().get(index).copied().unwrap_or_default();
                    div()
                        .debug_selector(move || format!("row {number}"))
                        .w_full()
                        .h(height(number))
                        .into_any_element()
                })
                .above(move |_, _| div().debug_selector(|| "slot".into()).h(slot.get()).into_any_element()),
            )
        }
    }

    /// What a test holds of an open chat.
    struct Open<'cx> {
        list: Entity<MessageListState>,
        rows: Rc<RefCell<Vec<u16>>>,
        drawn: Rc<RefCell<Vec<usize>>>,
        slot: Rc<Cell<Pixels>>,
        cx: &'cx mut VisualTestContext,
    }

    impl Open<'_> {
        /// Draws a frame, and another for what the first one changed.
        fn draw(&mut self) {
            for _ in 0_u8..2 {
                self.cx.run_until_parked();
                self.cx.update(|window, cx| drop(window.draw(cx)));
            }
            self.cx.run_until_parked();
        }

        /// Puts the row numbered `number` at `index`.
        fn insert(&mut self, index: usize, number: u16) {
            self.rows.borrow_mut().insert(index, number);
            self.list
                .update(self.cx, |list, cx| list.apply(ListChange::Insert { index }, cx));
        }

        /// Turns the wheel `distance` toward the top.
        fn scroll_up(&mut self, distance: f32) {
            self.cx.simulate_event(ScrollEvent {
                position: point(px(200.0), px(200.0)),
                delta: ScrollDelta::Pixels(point(px(0.0), px(distance))),
                ..Default::default()
            });
            self.draw();
        }

        /// Turns the wheel toward the top until the list stops there.
        fn scroll_to_top(&mut self) {
            for _ in 0_u8..20 {
                self.scroll_up(1000.0);
            }
        }

        /// Where the row numbered `number` starts, when it is drawn.
        fn top_of(&mut self, number: u16) -> Option<Pixels> {
            self.cx
                .debug_bounds(Box::leak(format!("row {number}").into_boxed_str()))
                .map(|bounds| bounds.top())
        }

        /// The first row that starts inside the viewport, and where.
        fn first_in_view(&mut self) -> (u16, Pixels) {
            let numbers = self.rows.borrow().clone();
            numbers
                .into_iter()
                .find_map(|number| {
                    let top = self.top_of(number)?;
                    (top >= px(0.0) && top < px(VIEWPORT)).then_some((number, top))
                })
                .unwrap()
        }

        /// Whether the list reports its top in view.
        fn top_in_view(&mut self) -> bool {
            self.list.read_with(self.cx, |list, _| list.is_top_in_view())
        }
    }

    /// Opens a chat of rows numbered from 0 up to `count`, with 10px over
    /// the first.
    fn open(cx: &mut TestAppContext, count: u16) -> Open<'_> {
        open_under(cx, count, px(10.0))
    }

    /// Opens a chat of rows numbered from 0 up to `count`, with `over`
    /// over the first.
    fn open_under(cx: &mut TestAppContext, count: u16, over: Pixels) -> Open<'_> {
        let slot = Rc::new(Cell::new(over));
        let rows = Rc::new(RefCell::new((0..count).collect::<Vec<_>>()));
        let drawn = Rc::new(RefCell::new(Vec::new()));
        let (chat, cx) = themed_window(cx, WindowAppearance::Light, |_, cx| {
            let list = cx.new(|cx| {
                let mut list = MessageListState::new(cx);
                list.apply(
                    ListChange::Reset {
                        count: usize::from(count),
                    },
                    cx,
                );
                list
            });
            Chat {
                list,
                rows: Rc::clone(&rows),
                drawn: Rc::clone(&drawn),
                slot: Rc::clone(&slot),
            }
        });
        let list = chat.read_with(cx, |chat, _| chat.list.clone());
        let mut open = Open {
            list,
            rows,
            drawn,
            slot,
            cx,
        };
        open.draw();
        open
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn it_opens_at_its_end(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        let last = chat.top_of(199).unwrap() + height(199);
        assert_eq!(
            last,
            px(VIEWPORT) - SPACE_4,
            "the last row sits `space-4` above the end"
        );
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn it_stays_at_its_end_as_a_row_arrives(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.insert(200, 500);
        chat.draw();
        assert_eq!(chat.top_of(500).unwrap() + height(500), px(VIEWPORT) - SPACE_4);
    }

    #[gpui::test]
    fn it_keeps_its_place_as_rows_arrive_above(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(2000.0);
        let (number, top) = chat.first_in_view();
        for older in [501, 502, 503] {
            chat.insert(0, older);
        }
        chat.draw();
        assert_eq!(chat.top_of(number), Some(top));
    }

    #[gpui::test]
    fn scrolled_up_it_stays_put_as_a_row_arrives_below(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(2000.0);
        let (number, top) = chat.first_in_view();
        chat.insert(200, 500);
        chat.draw();
        assert_eq!(chat.top_of(number), Some(top));
        assert_eq!(chat.top_of(500), None);
    }

    #[gpui::test]
    fn rows_arriving_above_the_top_leave_the_first_row_at_the_top(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_to_top();
        assert_eq!(chat.top_of(0), Some(px(10.0)), "under the slot");
        for (index, older) in [501, 502, 503].into_iter().enumerate() {
            chat.insert(index, older);
        }
        chat.draw();
        assert_eq!(chat.top_of(0), Some(px(0.0)));
        assert_eq!(chat.first_in_view().0, 0);
    }

    #[gpui::test]
    fn the_top_coming_into_view_is_reported_as_it_changes(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        assert!(!chat.top_in_view());
        let reports = Rc::new(Cell::new(0_u8));
        let counted = Rc::clone(&reports);
        let list = chat.list.clone();
        let _watching = chat
            .cx
            .update(|_, cx| cx.observe(&list, move |_, _| counted.set(counted.get().saturating_add(1))));
        chat.scroll_to_top();
        assert!(chat.top_in_view());
        let arriving = reports.get();
        assert!(arriving > 0, "nothing was reported");
        chat.list.update(chat.cx, |_, cx| cx.refresh_windows());
        chat.draw();
        assert_eq!(reports.get(), arriving, "a frame that changes nothing reports nothing");
    }

    #[gpui::test]
    fn the_top_is_reported_with_nothing_over_the_first_row(cx: &mut TestAppContext) {
        let mut chat = open_under(cx, 200, px(0.0));
        chat.scroll_to_top();
        assert!(chat.top_in_view());
        chat.scroll_up(-2000.0);
        assert!(!chat.top_in_view());
        chat.scroll_to_top();
        assert!(chat.top_in_view(), "the top came into view a second time");
    }

    #[gpui::test]
    fn rows_arriving_under_the_first_row_leave_the_row_they_moved_at_the_top(cx: &mut TestAppContext) {
        let mut chat = open_under(cx, 200, px(0.0));
        chat.scroll_to_top();
        for (index, older) in [(1, 501), (2, 502), (3, 503)] {
            chat.insert(index, older);
        }
        chat.draw();
        assert_eq!(chat.top_of(1), Some(px(0.0)));
        assert!(!chat.top_in_view(), "the rows that arrived are above the viewport");
        chat.scroll_to_top();
        assert!(chat.top_in_view());
    }

    #[gpui::test]
    fn what_is_over_the_first_row_shows_once_it_changes(cx: &mut TestAppContext) {
        let mut chat = open_under(cx, 200, px(0.0));
        chat.scroll_to_top();
        chat.slot.set(px(30.0));
        chat.list.update(chat.cx, MessageListState::redraw_above);
        chat.draw();
        assert_eq!(chat.cx.debug_bounds("slot").map(|bounds| bounds.top()), Some(px(0.0)));
        assert_eq!(chat.top_of(0), Some(px(30.0)));
    }

    #[gpui::test]
    fn a_short_list_has_its_top_in_view(cx: &mut TestAppContext) {
        let mut chat = open(cx, 3);
        assert!(chat.top_in_view());
    }

    #[gpui::test]
    fn two_hundred_rows_draw_only_what_fits(cx: &mut TestAppContext) {
        let chat = open(cx, 200);
        let mut drawn = chat.drawn.borrow().clone();
        drawn.sort_unstable();
        drawn.dedup();
        assert!(drawn.len() < 60, "{} rows drawn", drawn.len());
    }
}
