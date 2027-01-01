//! The list a channel's messages scroll in, newest at the bottom. It is
//! gpui-component's `MessageScroller`: rows are drawn only near the
//! viewport, the list stays at its end as rows arrive there, and keeps its
//! place as rows arrive above. Its first row is a slot over the oldest
//! message, for what loads the ones before it, and it reports when less
//! than its own height of rows is left above what it shows. Once more
//! than its height of rows is below what it shows, a button over its
//! bottom edge takes it back to its end.

use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use core::iter;
use std::time::Instant;

use gpui::ListOffset;
use gpui::{
    AnyElement, App, AppContext as _, Context, DispatchPhase, ElementId, Entity, IntoElement, ParentElement as _,
    Pixels, RenderOnce, ScrollEvent, StyleRefinement, Styled as _, WeakEntity, Window, canvas, div, px,
};
use gpui_component::message_scroller::{MessageScroller, MessageScrollerState};

use crate::messages;
use crate::ui::button::{Button, Size, Variant};
use crate::ui::icon::IconName;
use crate::ui::motion::{Curve, DURATION_BASE, DURATION_QUICK, Timing, part_key, use_toggle};
use crate::ui::theme::{SPACE_3, SPACE_4, Scheme};

/// How far the jump button rises as it shows.
const JUMP_RISE: Pixels = px(8.0);

/// The scroller's rows before the first message: the slot.
const SLOT: usize = 1;

/// What draws the row at an index.
type DrawRow = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
/// What draws the slot over the first row.
type DrawSlot = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One change to the rows a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListChange {
    /// `count` rows arrived at `index`, one under the other; the rows
    /// from there on moved down.
    Insert {
        /// Where the first new row is.
        index: usize,
        /// How many rows arrived.
        count: usize,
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

/// How far a message list is scrolled, whether it is near its top or far
/// from its end, and any glide back to its end.
pub struct MessageListState {
    /// The scroller's rows: the slot, then one per message row.
    scroller: Entity<MessageScrollerState>,
    /// Whether the last frame left less than the list's height of rows
    /// above the viewport.
    near_top: bool,
    /// Whether the last frame left more than the list's height of rows
    /// below the viewport.
    far_from_end: bool,
    /// When a jump to the end started gliding over the last screen.
    glide: Option<Instant>,
    /// What the frames drew, for the state to read once each ends.
    drawn: Rc<Drawn>,
}

/// What the frames drew of a list.
#[derive(Default)]
struct Drawn {
    /// How tall each of the scroller's rows was when last drawn; `None`
    /// for a row not drawn since it arrived or changed.
    heights: RefCell<Vec<Option<Pixels>>>,
    /// How tall the list is.
    height: Cell<Pixels>,
    /// Whether the state is already due to record the frame being drawn.
    recording: Cell<bool>,
}

impl Drawn {
    /// How much is above a viewport whose top is `top`: the rows before
    /// it and the part of its own row scrolled past. A row not drawn yet
    /// counts as the mean of the ones that were.
    #[expect(
        clippy::arithmetic_side_effects,
        clippy::float_arithmetic,
        reason = "pixel lengths and a count of rows are small"
    )]
    fn above(&self, top: ListOffset) -> Pixels {
        // The drawn rows' heights and how many there are; then the same
        // for the rows above the viewport, with how many of those are
        // not drawn.
        let (mut sum, mut drawn) = (px(0.0), 0.0_f32);
        let (mut above, mut undrawn_above) = (top.offset_in_item, 0.0_f32);
        for (index, height) in self.heights.borrow().iter().enumerate() {
            match height {
                Some(height) => {
                    sum += *height;
                    drawn += 1.0;
                    if index < top.item_ix {
                        above += *height;
                    }
                }
                None if index < top.item_ix => undrawn_above += 1.0,
                None => {}
            }
        }
        if drawn > 0.0 {
            above += sum / drawn * undrawn_above;
        }
        above
    }

    /// How tall a row not drawn yet counts as, the mean of the ones that
    /// were, and how tall all the rows are with it.
    #[expect(
        clippy::arithmetic_side_effects,
        clippy::float_arithmetic,
        reason = "pixel lengths and a count of rows are small"
    )]
    fn estimate(&self) -> (Pixels, Pixels) {
        let heights = self.heights.borrow();
        let (mut sum, mut drawn, mut undrawn) = (px(0.0), 0.0_f32, 0.0_f32);
        for height in heights.iter() {
            match height {
                Some(height) => {
                    sum += *height;
                    drawn += 1.0;
                }
                None => undrawn += 1.0,
            }
        }
        let mean = if drawn > 0.0 { sum / drawn } else { px(0.0) };
        (mean, sum + mean * undrawn)
    }

    /// How much is below a viewport whose top is `top`.
    #[expect(clippy::arithmetic_side_effects, reason = "pixel lengths are small")]
    fn below(&self, top: ListOffset) -> Pixels {
        let (_, total) = self.estimate();
        (total - self.above(top) - self.height.get()).max(px(0.0))
    }

    /// Where the viewport's top is when `distance` is left below it.
    #[expect(clippy::arithmetic_side_effects, reason = "pixel lengths are small")]
    fn top_leaving(&self, distance: Pixels) -> ListOffset {
        let (mean, total) = self.estimate();
        let heights: Vec<Pixels> = self
            .heights
            .borrow()
            .iter()
            .map(|height| height.unwrap_or(mean))
            .collect();
        let mut left = (total - self.height.get() - distance).max(px(0.0));
        for (item_ix, height) in heights.iter().copied().enumerate() {
            if left < height {
                return ListOffset {
                    item_ix,
                    offset_in_item: left,
                };
            }
            left -= height;
        }
        ListOffset {
            item_ix: heights.len().saturating_sub(1),
            offset_in_item: px(0.0),
        }
    }
}

impl MessageListState {
    /// A list with no rows, at its end.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            scroller: cx.new(|cx| MessageScrollerState::new(SLOT, cx)),
            near_top: false,
            far_from_end: false,
            glide: None,
            drawn: Rc::new(Drawn {
                heights: RefCell::new(vec![None; SLOT]),
                height: Cell::default(),
                recording: Cell::default(),
            }),
        }
    }

    /// Applies `change` to the rows. A list at its end stays there, and a
    /// list scrolled elsewhere keeps the row at the top of its viewport in
    /// place. A row arriving under the top of a list scrolled to its top,
    /// as an older page does, leaves the row it moved down at the top of
    /// the viewport. Rows that arrive leave the list not near its top
    /// until a frame has drawn them and measured what is above.
    pub fn apply(&mut self, change: ListChange, cx: &mut Context<Self>) {
        self.forget_heights(change);
        if matches!(
            change,
            ListChange::Insert { index: _, count: _ } | ListChange::Reset { count: _ }
        ) {
            self.near_top = false;
        }
        self.scroller.update(cx, |scroller, cx| match change {
            ListChange::Insert { index, count } => {
                let at = index.saturating_add(SLOT);
                // The scroller keeps the row at the top of the viewport in
                // place, which at the list's top is the slot or the first
                // row: rows arriving right under it would push the rest
                // down.
                let under_the_top = at <= SLOT.saturating_add(1)
                    && at < scroller.item_count()
                    && !scroller.is_following_tail()
                    && scroller.logical_scroll_top().item_ix < at;
                scroller.splice(at..at, count, cx);
                if under_the_top {
                    scroller.scroll_to_item(at.saturating_add(count), cx);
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

    /// Keeps the drawn heights in step with `change`: a row that arrived
    /// or changed has none until it is drawn.
    fn forget_heights(&self, change: ListChange) {
        let mut heights = self.drawn.heights.borrow_mut();
        match change {
            ListChange::Insert { index, count } => {
                let at = index.saturating_add(SLOT).min(heights.len());
                heights.splice(at..at, iter::repeat_n(None, count));
            }
            ListChange::Remove { index } => {
                let at = index.saturating_add(SLOT);
                if at < heights.len() {
                    heights.remove(at);
                }
            }
            ListChange::Set { index } => {
                if let Some(height) = heights.get_mut(index.saturating_add(SLOT)) {
                    *height = None;
                }
            }
            ListChange::Reset { count } => *heights = vec![None; count.saturating_add(SLOT)],
        }
    }

    /// Scrolls so the row at `index` is at the top of the view.
    pub fn scroll_to_row(&mut self, index: usize, cx: &mut Context<Self>) {
        self.scroller.update(cx, |scroller, cx| {
            // An index past the rows scrolls nowhere.
            scroller.scroll_to_item(index.saturating_add(SLOT), cx);
        });
    }

    /// Takes the list to its newest row, where it then stays as rows
    /// arrive: at once under reduced motion, else gliding over the last
    /// screen from one screen above the end.
    fn jump_to_end(&mut self, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            self.glide = None;
            self.scroll_to_end(cx);
            return;
        }
        self.glide = Some(cx.background_executor().now());
        self.step_glide(cx);
    }

    /// Moves a glide on to where it is now; at its end, scrolls to the
    /// end itself.
    #[expect(
        clippy::arithmetic_side_effects,
        clippy::float_arithmetic,
        reason = "a share of the list's height"
    )]
    fn step_glide(&mut self, cx: &mut Context<Self>) {
        let Some(started) = self.glide else {
            return;
        };
        let elapsed = cx.background_executor().now().saturating_duration_since(started);
        let done = elapsed.as_secs_f32() / DURATION_BASE.as_secs_f32();
        if done >= 1.0 {
            self.glide = None;
            self.scroll_to_end(cx);
            return;
        }
        let left = self.drawn.height.get() * (1.0 - Curve::Out.ease(done));
        let top = self.drawn.top_leaving(left);
        self.scroller.update(cx, |scroller, cx| {
            // A top past the rows scrolls nowhere.
            scroller.scroll_to_offset(top, cx);
        });
        cx.notify();
    }

    /// Scrolls to the newest row, where the list then stays as rows
    /// arrive.
    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.scroller.update(cx, MessageScrollerState::scroll_to_end);
    }

    /// Whether the list is near its top: less than its own height of rows
    /// is above what it shows. A list no taller than its rows' room is.
    /// Observers are notified when this changes.
    #[must_use]
    pub const fn is_near_top(&self) -> bool {
        self.near_top
    }

    /// Measures what is over the first row afresh, after it changed, and
    /// brings it into view in a list scrolled to its very top.
    pub fn redraw_above(&mut self, cx: &mut Context<Self>) {
        self.scroller.update(cx, |scroller, cx| {
            if let Some(height) = self.drawn.heights.borrow_mut().first_mut() {
                *height = None;
            }
            scroller.remeasure_items(0..SLOT, cx);
            let top = scroller.logical_scroll_top();
            if !scroller.is_following_tail() && top.item_ix <= SLOT && top.offset_in_item == px(0.0) {
                scroller.scroll_to_item(0, cx);
            }
        });
    }

    /// Records where the frame that just ended left the list scrolled.
    fn record_frame(&mut self, cx: &mut Context<Self>) {
        self.drawn.recording.set(false);
        let top = self.scroller.read(cx).logical_scroll_top();
        let near = self.drawn.above(top) < self.drawn.height.get();
        let far = self.drawn.below(top) > self.drawn.height.get();
        if self.near_top != near || self.far_from_end != far {
            self.near_top = near;
            self.far_from_end = far;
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
    above: DrawSlot,
}

impl MessageList {
    /// The list `state` holds, drawing the row at each index with `row`
    /// and `above` over the first one, where it scrolls with the rows.
    pub fn new(
        id: impl Into<ElementId>,
        state: &Entity<MessageListState>,
        row: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
        above: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            row: Box::new(row),
            above: Box::new(above),
        }
    }
}

impl RenderOnce for MessageList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (scroller, drawn, far_from_end, gliding) = {
            let state = self.state.read(cx);
            (
                state.scroller.clone(),
                Rc::clone(&state.drawn),
                state.far_from_end,
                state.glide.is_some(),
            )
        };
        if gliding {
            let state = self.state.downgrade();
            window.on_next_frame(move |_, cx| {
                // A list already gone has no glide to move on.
                drop(state.update(cx, MessageListState::step_glide));
            });
        }
        let shown = use_toggle(
            part_key(&self.id, "jump"),
            far_from_end && !gliding,
            Timing::new(DURATION_BASE, Curve::Out),
            Timing::new(DURATION_QUICK, Curve::In),
            window,
            cx,
        );
        let jump = (shown > 0.0).then(|| jump_button(&self.state, shown, cx));
        let stopping = self.state.downgrade();
        // The wheel and the frame's own layout move the list without
        // telling the state: where the frame left it is recorded once the
        // frame ends, however many times the frame builds the list.
        if !drawn.recording.replace(true) {
            let state = self.state.downgrade();
            cx.defer(move |cx| {
                // A list already gone has nothing to record.
                drop(state.update(cx, MessageListState::record_frame));
            });
        }
        let (row, above) = (self.row, self.above);
        let rows = Rc::clone(&drawn);
        let list = MessageScroller::new(self.id, scroller, move |index, window, cx| {
            let content = match index.checked_sub(SLOT) {
                Some(row_index) => row(row_index, window, cx),
                None => above(window, cx),
            };
            let rows = Rc::clone(&rows);
            div()
                .w_full()
                .on_children_prepainted(move |children, _, _| {
                    if let (Some(height), Some(content)) = (rows.heights.borrow_mut().get_mut(index), children.first())
                    {
                        *height = Some(content.size.height);
                    }
                })
                .child(content)
                .into_any_element()
        })
        .jump_button(false)
        .with_row_style(StyleRefinement::default().px_0().pb_0())
        .with_list_style(StyleRefinement::default().pt(px(0.0)).pb(SPACE_4));
        div()
            .relative()
            .size_full()
            .on_children_prepainted(move |children, _, _| {
                if let Some(list) = children.get(1) {
                    drawn.height.set(list.size.height);
                }
            })
            // First, so it hears the wheel before the list takes it.
            .child(stopped_by_the_wheel(stopping))
            .child(list)
            .children(jump)
    }
}

/// What has the wheel over the list take over from `state`'s glide.
fn stopped_by_the_wheel(state: WeakEntity<MessageListState>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && bounds.contains(&event.position) {
                    drop(state.update(cx, |state, _| state.glide = None));
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The button over the list's bottom edge that takes `state` to its end,
/// `shown` of the way in.
#[expect(
    clippy::arithmetic_side_effects,
    clippy::float_arithmetic,
    reason = "a share of a small rise"
)]
fn jump_button(state: &Entity<MessageListState>, shown: f32, cx: &App) -> AnyElement {
    let scheme = *cx.global::<Scheme>();
    let state = state.clone();
    div()
        .absolute()
        .right(SPACE_4)
        .bottom(SPACE_3 - JUMP_RISE * (1.0 - shown))
        .opacity(shown)
        .child(
            div().rounded_full().shadow(vec![scheme.shadow_md.into()]).child(
                Button::new("jump to latest", messages::JUMP_TO_LATEST)
                    .icon(IconName::ArrowDown)
                    .variant(Variant::Secondary)
                    .size(Size::Sm)
                    .on_click(move |_, _, cx| state.update(cx, MessageListState::jump_to_end)),
            ),
        )
        .into_any_element()
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;
    use std::thread::sleep;

    use gpui::{
        InteractiveElement as _, Modifiers, Render, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
        WindowAppearance, point,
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
            div().w(px(VIEWPORT)).h(px(VIEWPORT)).child(MessageList::new(
                "chat",
                &self.list,
                move |index, _, _| {
                    drawn.borrow_mut().push(index);
                    let number = rows.borrow().get(index).copied().unwrap_or_default();
                    div()
                        .debug_selector(move || format!("row {number}"))
                        .w_full()
                        .h(height(number))
                        .into_any_element()
                },
                move |_, _| div().debug_selector(|| "slot".into()).h(slot.get()).into_any_element(),
            ))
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
            self.list.update(self.cx, |list, cx| {
                list.apply(ListChange::Insert { index, count: 1 }, cx);
            });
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

        /// Whether the button that jumps to the newest row shows.
        fn offers_jump(&mut self) -> bool {
            self.cx.debug_bounds(JUMP).is_some()
        }

        /// Clicks the button that jumps to the newest row.
        fn jump(&mut self) {
            let center = self.cx.debug_bounds(JUMP).unwrap().center();
            self.cx.simulate_click(center, Modifiers::none());
            self.draw();
        }

        /// Lets `time` pass, then delivers the next frame.
        fn after(&mut self, time: Duration) {
            self.cx.executor().advance_clock(time);
            self.cx.update(|window, cx| {
                window.simulate_next_frame(cx);
            });
            self.draw();
        }

        /// Whether the row numbered `number` is in the viewport.
        #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
        fn shows(&mut self, number: u16) -> bool {
            self.top_of(number)
                .is_some_and(|top| top < px(VIEWPORT) && top + height(number) > px(0.0))
        }

        /// Draws frames until `done` holds, a second at most.
        fn draw_until(&mut self, mut done: impl FnMut(&mut Self) -> bool) -> bool {
            for _ in 0_u8..100 {
                if done(self) {
                    return true;
                }
                sleep(Duration::from_millis(10));
                self.draw();
            }
            done(self)
        }

        /// Whether the list reports that it is near its top.
        fn near_top(&mut self) -> bool {
            self.list.read_with(self.cx, |list, _| list.is_near_top())
        }
    }

    /// The debug label of the button that jumps to the newest row.
    const JUMP: &str = "button Jump to latest";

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
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn scrolling_to_the_end_shows_the_last_row_and_the_ones_that_arrive(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(2000.0);
        assert_eq!(chat.top_of(199), None);

        chat.list.update(chat.cx, MessageListState::scroll_to_end);
        chat.insert(200, 500);
        chat.draw();

        assert_eq!(chat.top_of(500).unwrap() + height(500), px(VIEWPORT) - SPACE_4);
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
    fn nearing_the_top_is_reported_as_it_changes(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        assert!(!chat.near_top());
        let reports = Rc::new(Cell::new(0_u8));
        let counted = Rc::clone(&reports);
        let list = chat.list.clone();
        let _watching = chat
            .cx
            .update(|_, cx| cx.observe(&list, move |_, _| counted.set(counted.get().saturating_add(1))));
        chat.scroll_to_top();
        assert!(chat.near_top());
        let arriving = reports.get();
        assert!(arriving > 0, "nothing was reported");
        chat.list.update(chat.cx, |_, cx| cx.refresh_windows());
        chat.draw();
        assert_eq!(reports.get(), arriving, "a frame that changes nothing reports nothing");
    }

    #[gpui::test]
    fn nearing_the_top_is_reported_each_time(cx: &mut TestAppContext) {
        let mut chat = open_under(cx, 200, px(0.0));
        chat.scroll_to_top();
        assert!(chat.near_top());
        chat.scroll_up(-2000.0);
        assert!(!chat.near_top());
        chat.scroll_to_top();
        assert!(chat.near_top(), "the list neared its top a second time");
    }

    #[gpui::test]
    fn at_its_top_it_stays_put_as_a_row_arrives_further_down(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_to_top();
        chat.insert(100, 501);
        chat.draw();
        assert_eq!(chat.top_of(0), Some(px(10.0)), "under the slot");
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
    }

    #[gpui::test]
    fn it_is_near_its_top_with_less_than_its_height_above(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_to_top();
        chat.scroll_up(-300.0);
        assert_eq!(chat.top_of(0), None, "the first row is above the viewport");
        assert!(chat.near_top(), "300px are above a list 400px tall");
        chat.scroll_up(-300.0);
        assert!(!chat.near_top(), "600px are above a list 400px tall");
        chat.scroll_up(300.0);
        assert!(chat.near_top());
    }

    #[gpui::test]
    fn a_page_of_rows_arriving_above_leaves_it_far_from_its_top(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_to_top();
        chat.scroll_up(-100.0);
        assert!(chat.near_top());
        for older in 500..550 {
            chat.insert(0, older);
        }
        chat.draw();
        assert!(!chat.near_top(), "fifty rows nobody has drawn are above");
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
    fn a_short_list_is_near_its_top(cx: &mut TestAppContext) {
        let mut chat = open(cx, 3);
        assert!(chat.near_top());
    }

    #[gpui::test]
    fn two_hundred_rows_draw_only_what_fits(cx: &mut TestAppContext) {
        let chat = open(cx, 200);
        let mut drawn = chat.drawn.borrow().clone();
        drawn.sort_unstable();
        drawn.dedup();
        assert!(drawn.len() < 60, "{} rows drawn", drawn.len());
    }

    #[gpui::test]
    fn at_its_end_it_offers_no_jump(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        assert!(!chat.offers_jump());
    }

    #[gpui::test]
    fn less_than_a_screen_up_it_offers_no_jump(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(300.0);
        assert!(!chat.offers_jump());
    }

    #[gpui::test]
    fn more_than_a_screen_up_it_offers_a_jump(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(1000.0);
        assert!(chat.draw_until(Open::offers_jump));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_jump_sits_at_the_right_over_the_bottom_edge(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.cx.update(|_, cx| cx.set_reduce_motion(true));
        chat.scroll_up(1000.0);
        let button = chat.cx.debug_bounds(JUMP).unwrap();
        assert_eq!(button.right(), px(VIEWPORT) - SPACE_4);
        assert_eq!(button.bottom(), px(VIEWPORT) - SPACE_3);
    }

    #[gpui::test]
    fn with_reduced_motion_a_jump_lands_at_the_end_at_once(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.cx.update(|_, cx| cx.set_reduce_motion(true));
        chat.scroll_up(1000.0);
        chat.jump();
        assert!(chat.shows(199), "the newest row shows");
        assert!(!chat.offers_jump());
    }

    #[gpui::test]
    fn a_jump_glides_over_the_last_screen(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(1000.0);
        chat.jump();
        assert!(!chat.shows(199), "the glide starts a screen above the end");
        chat.after(DURATION_BASE);
        assert!(chat.shows(199));
        assert!(chat.draw_until(|chat| !chat.offers_jump()));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn after_a_jump_it_follows_rows_that_arrive(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(1000.0);
        chat.jump();
        chat.after(DURATION_BASE);
        chat.insert(200, 500);
        chat.draw();
        assert_eq!(chat.top_of(500).unwrap() + height(500), px(VIEWPORT) - SPACE_4);
    }

    #[gpui::test]
    fn the_wheel_stops_a_glide(cx: &mut TestAppContext) {
        let mut chat = open(cx, 200);
        chat.scroll_up(1000.0);
        chat.jump();
        chat.scroll_up(1000.0);
        chat.after(DURATION_BASE);
        assert!(!chat.shows(199), "the list stayed where the wheel left it");
    }
}
