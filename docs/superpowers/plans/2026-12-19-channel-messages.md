# Messages in a Channel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Picking a row in the channel column shows that room's messages in the main pane.

**Architecture:** `loaf-core` wraps matrix-sdk-ui's `Timeline` behind `Rooms::timeline`, turning its items into rows ready to draw (day, lead or continued message, emote) reported as a `LiveList`, with a load state beside it. `loaf-desktop` draws the rows with new `ui/` components on gpui-component's `MessageScroller` and asks core for older pages as the list's top comes into view.

**Tech Stack:** Rust, matrix-sdk 0.19.1, matrix-sdk-ui 0.19.1, eyeball-im, chrono 0.4, gpui-pre 0.3.14, gpui-component 0.11.0, wiremock.

**Spec:** `docs/superpowers/specs/2026-12-19-channel-messages-design.md`. Wires: https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf#page-messages. Message component spec: `~/.claude/skills/Loaf.moe Design System/design-system/components/Message/README.md`.

## Global Constraints

- Read `CLAUDE.md`, `docs/rust-style.md` and `docs/agent-lessons.md` first.
- No matrix-sdk or matrix-sdk-ui type in `loaf-core`'s public API. Every use of the SDK's timeline is in `crates/loaf-core/src/timeline/sdk.rs`.
- Workspace lints: no `unwrap`, `expect`, `panic`, indexing, `as` casts or float arithmetic outside tests; `unsafe` is forbidden.
- Code under `features/` draws only with components from `ui/`.
- Every on-screen string is a `const` or a function in `crates/loaf-desktop/src/messages.rs`; tests name text through it.
- No test checks a label, a fixed sentence, a size or a one-line lookup against its own literal.
- Function names are verbs for what they do; struct names are nouns. Comments and commits say what the thing does, with no "instead of" contrasts.
- Only what the wires show is built: no jump-to-latest button, no context menu, no "edited" mark.
- Run single tests while working (`mise exec -- cargo nextest run -p <crate> <name>`); run `mise run check` once per task batch, and it must exit 0 before the last task.
- Commit after each task with the trailer `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`. Do not push.
- Keep the spec current: a decision that differs from it is written into it in the same commit.

## Review Focus

- A very long unbroken word or JSON string: it wraps inside the pane and never widens it (Task 7 test).
- A room switched while a page of older messages is in flight: the new pane never shows the old room's rows or states (Task 9 test).
- A sender whose display name arrives after their message: the row's name updates in place as one set (Task 3 test).
- A display name that is empty or only spaces: the row shows the user id's local part (Task 9 test).
- Signing out, or a room the account hasn't joined: `rows()` is empty and ended, `states()` is ended, `load_older()` does nothing (Task 3 test).

---

## File Structure

Core (`crates/loaf-core/`):
- `src/timeline.rs`: the public area: `Timeline`, `TimelineStates`, re-exports.
- `src/timeline/rows.rs`: row types and `rows_of`, which works out days, runs and places. No SDK types.
- `src/timeline/load.rs`: `TimelineState`, `Load`, `OlderLoad`, `LoadError`.
- `src/timeline/sdk.rs`: builds and follows the SDK timeline; maps its items and errors.
- `src/rooms.rs`: `Rooms::timeline`. `src/rooms/sdk.rs`, `src/rooms/service.rs`: hand out the joined room.
- `src/test_support.rs`: events in a synced room, and the `/messages` answer.
- `tests/integration/timeline.rs`: the integration tests.

Desktop (`crates/loaf-desktop/`):
- `src/messages.rs`: the new words.
- `src/ui/loading_loaf.rs`, `src/ui/message.rs`, `src/ui/message_list.rs`: the components.
- `src/bridge.rs`: `TimelineModel`.
- `src/features/shell/conversation.rs`: the pane. `src/features/shell.rs`: opens and closes it.
- `tests/integration/messages.rs`: the integration tests.

---

### Task 1: Events in the mock homeserver

**Files:**
- Modify: `crates/loaf-core/src/test_support.rs`
- Test: `crates/loaf-core/tests/integration/timeline.rs` (created in Task 3; this task is exercised there)

**Interfaces:**
- Produces:
  - `pub struct SyncedEvent` with `SyncedEvent::message(id: &str, sender: &str, sent_ms: u64, msgtype: &str, body: &str) -> Self`, `SyncedEvent::raw(event: serde_json::Value) -> Self`, `fn to_json(&self) -> Value`.
  - `SyncedRoom::with_events(self, events: &[SyncedEvent]) -> Self`: the events sliding sync sends in the room's `timeline`, oldest first, with `prev_batch` set to `"older"`.
  - `SyncedRoom::with_members(self, members: &[(&str, &str)]) -> Self`: `m.room.member` join events (user id, display name) in the room's required state.
  - `pub struct MessagesAnswer` with `set(&self, events: &[SyncedEvent], end: Option<&str>)` and `refuse(&self, errcode: &str, error: &str)`, and `pub async fn mount_messages(server: &MatrixMockServer, room: &str, events: &[SyncedEvent], end: Option<&str>) -> MessagesAnswer`: answers `GET /rooms/{room}/messages` (direction `b`) with `chunk` newest first; `end: None` means the start of the room.

- [ ] **Step 1:** Add the types and functions above, following `RoomListAnswer` and `HierarchyAnswer` in the same file for the shared-answer shape.
- [ ] **Step 2:** `mise exec -- cargo clippy -p loaf-core --all-targets --features test-support`. Expected: no warnings.
- [ ] **Step 3:** Commit: `test(core): the mock homeserver sends a room's events`.

### Task 2: Rows, days and runs

**Files:**
- Create: `crates/loaf-core/src/timeline.rs`, `crates/loaf-core/src/timeline/rows.rs`
- Modify: `crates/loaf-core/src/lib.rs` (`pub mod timeline;`), `crates/loaf-core/Cargo.toml` (`chrono = { version = "0.4.45", default-features = false, features = ["clock"] }`)
- Test: unit tests in `rows.rs`

**Interfaces:**
- Produces (all `pub`, `Clone + Debug + PartialEq + Eq`, re-exported from `loaf_core::timeline`):
  - `TimelineRow::{Day(Date), Message(Message), Emote(Emote)}`, `impl Keyed for TimelineRow` with `Key = RowKey` (`RowKey::{Day(Date), Event(EventId)}`).
  - `Message { id: EventId, sender: Sender, sent: Timestamp, place: RunPlace, content: MessageContent }`, `RunPlace::{Lead, Continued}`.
  - `MessageContent::{Text(Text), Notice(Notice), Unknown(Unknown)}`; `Text { body: String }`, `Notice { body: String }`, `Unknown { json: String }`.
  - `Emote { id: EventId, sender: Sender, sent: Timestamp, action: String }`.
  - `Sender { id: UserId, name: Option<String> }` (`UserId` is `loaf_core::session::UserId`).
  - `EventId(String)` with `as_str`; `Timestamp(u64)` with `Timestamp::from_millis(u64)`, `as_millis`; `Date { year: i32, month: u8, day: u8 }` with `Date::new`, and `Date::local(Timestamp) -> Date` through `chrono::Local`.
  - `pub(crate) enum Item { Day(Date), Event(Event) }`, `pub(crate) struct Event { id, sender, sent, content: Content }`, `pub(crate) enum Content { Text(Text), Notice(Notice), Emote(String), Unknown(Unknown) }`.
  - `pub(crate) fn rows_of(items: &[Item]) -> Vec<TimelineRow>`.

- [ ] **Step 1: Write the failing tests** in `rows.rs`, built from small helpers `said(id, sender, content)` and `day(y, m, d)`:
  - `one_persons_messages_lead_then_continue`: three texts from `@mika` give places `Lead, Continued, Continued`.
  - `another_sender_starts_a_run`: `@mika, @mika, @juno, @mika` gives `Lead, Continued, Lead, Lead`.
  - `a_day_starts_a_run`: `@mika`, `Day`, `@mika` gives `Lead`, the `Day` row, `Lead`.
  - `an_emote_ends_the_run_and_the_next_message_leads`: `@mika` text, `@mika` emote, `@mika` text gives `Message(Lead)`, `Emote`, `Message(Lead)`.
  - `an_unknown_event_sits_in_a_run`: `@juno` text then `@juno` unknown gives `Lead, Continued`, the second with `MessageContent::Unknown`.
  - `a_removed_lead_hands_the_lead_on`: `rows_of` over `[a, b]` from one sender, then over `[b]`, gives `b` as `Continued` then `Lead`.
- [ ] **Step 2:** `mise exec -- cargo nextest run -p loaf-core rows`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement the types and `rows_of`. A message is `Lead` when the row before it is absent, a `Day`, an `Emote`, or a `Message` whose sender id differs; otherwise `Continued`.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(core): a room's events as rows with days and runs`.

### Task 3: A room's timeline as a live list

**Files:**
- Create: `crates/loaf-core/src/timeline/sdk.rs`, `crates/loaf-core/tests/integration/timeline.rs`
- Modify: `crates/loaf-core/src/timeline.rs`, `crates/loaf-core/src/rooms.rs`, `crates/loaf-core/src/rooms/sdk.rs`, `crates/loaf-core/src/rooms/service.rs`, `crates/loaf-core/tests/integration/main.rs`

**Interfaces:**
- Consumes: Task 1's test support; Task 2's `Item`, `rows_of`, row types; `LiveList`, `reconcile`, `shared_list`/`list_of` and `AbortOnDrop` from `rooms`.
- Produces:
  - `Rooms::timeline(&self, room: &RoomId) -> Timeline`.
  - `pub struct Timeline` with `pub fn rows(&self) -> LiveList<TimelineRow>`. Dropping the `Timeline` stops the work and ends its lists. For a signed-out account or a room that isn't joined, `rows()` is `LiveList::ended()`.
  - `pub(crate)` in `rooms/sdk.rs`: `AccountSync::joined_room(&self, room: &RoomId) -> Option<matrix_sdk::Room>`.
  - `pub(crate)` in `timeline/sdk.rs`: `async fn build(room: &matrix_sdk::Room) -> Result<SdkTimeline, LoadError>` (the error type lands in Task 4; until then return the SDK error's text in a private struct), `SdkTimeline::follow(self, publish: impl FnMut(Vec<Item>))`, and `fn item_of(item: &matrix_sdk_ui::timeline::TimelineItem) -> Option<Item>`.

- [ ] **Step 1: Write the failing integration tests** in `timeline.rs`, with a fixture that signs in (`launch_signed_in`), mounts sliding sync with one room `!general:example.org` holding events, waits for `SyncState::Ready`, and opens `account(&core).rooms().timeline(&room)`. Events more than a day apart are 48 hours apart. A helper `rows_when(list, predicate)` awaits `next()` until the rows satisfy it, under `timeout`.
  - `text_notice_and_emote_become_their_rows`: an `m.text`, `m.notice` and `m.emote` from `@mika` give `Message(Text{"morning"})`, `Message(Notice{..})`, `Emote{action: "waves"}`, under one `Day`.
  - `an_event_loaf_cant_draw_carries_its_json`: an `m.image` message, an `m.room.topic` state event and an event of type `moe.loaf.custom` each give `MessageContent::Unknown`; parse `json` and assert its `type` and `event_id` equal what was sent.
  - `days_split_rows`: two events 48 hours apart give `Day, Message(Lead), Day, Message(Lead)` with `Date::local` of each timestamp.
  - `an_edit_changes_its_row_with_one_set`: after the first rows arrive, sync an `m.replace` edit; the next batch is exactly one `VectorDiff::Set` and the row's body is the new text.
  - `a_reaction_adds_no_row`: sync an `m.reaction`, then a second text; the batch that arrives holds only the text's insert.
  - `deleting_a_message_removes_its_row`: sync an `m.room.redaction` of the first of two messages from one sender; the first row goes and the second becomes `Lead`.
  - `a_name_that_arrives_later_updates_the_row`: a message from a sender with no member event has `name: None`; after syncing their `m.room.member` with a display name, the row is set with `name: Some(..)`.
  - `a_room_that_isnt_joined_is_ended`: `timeline(&"!nowhere:example.org")`'s `rows().next()` is `None`.
  - `signing_out_ends_the_rows`: after `sign_out`, a list taken before ends.
  - `dropping_the_timeline_ends_its_rows`: take `rows()`, drop the `Timeline`; the list's `next()` is `None`.
- [ ] **Step 2:** `mise exec -- cargo nextest run -p loaf-core timeline`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement.
  - `build`: `TimelineBuilder::new(room).with_focus(TimelineFocus::Live { hide_threaded_events: false }).add_failed_to_parse(true).event_filter(..)`. The filter returns `false` for an `m.room.message` whose relation is a replacement, for `m.reaction`, and for an `m.room.redaction` that redacts an event; `true` otherwise.
  - `follow`: `subscribe()`, keep the items in a `Vector`, apply each batch, and call `publish` with `item_of` over the whole vector.
  - `item_of`: a `DateDivider` gives `Item::Day(Date::local(..))`; `ReadMarker` and `TimelineStart` give `None`; an event item whose content is redacted gives `None`; an `m.room.message` of `Text`, `Notice` or `Emote` gives that content with `Message::body()`; every other event item gives `Content::Unknown` with `original_json().json().get()`. An event item with no `event_id` or no `original_json` gives `None` and logs at `warn`.
  - `Timeline::new` spawns one task on the service's runtime that builds, follows and `reconcile`s `rows_of` into a shared `ObservableVector`; `rows()` is `list_of` that vector. The task owns the vector and the `Timeline` holds the task's `AbortOnDrop`, so dropping the `Timeline` drops the vector and ends each list.
- [ ] **Step 4:** Run the tests. Expected: PASS. If the SDK gives a kind no `original_json`, stop and report it with the kind before going on (the spec asks for this).
- [ ] **Step 5:** Commit: `feat(core): a room's messages as a live list`.

### Task 4: Loading, older pages and failures

**Files:**
- Create: `crates/loaf-core/src/timeline/load.rs`
- Modify: `crates/loaf-core/src/timeline.rs`, `crates/loaf-core/src/timeline/sdk.rs`, `crates/loaf-core/tests/integration/timeline.rs`

**Interfaces:**
- Consumes: `Unreachable`, `Refusal` (`loaf_core::session`), `retry.rs`'s backoff.
- Produces:
  - `TimelineState { newest: Load, older: OlderLoad }`; `Load::{Loading, Loaded, Failed(LoadError)}`; `OlderLoad::{More, Loading, Failed(LoadError), Start}`; `LoadError::{CouldntReach(Unreachable), Refused(Refusal), Sdk { message: String }}` with `From<matrix_sdk_ui::timeline::Error>` and `From<matrix_sdk_ui::timeline::PaginationError>` in `sdk.rs`. All `Clone + Debug + PartialEq + Eq`.
  - `Timeline::states(&self) -> TimelineStates` with `get(&self) -> TimelineState` and `async next(&mut self) -> Option<TimelineState>`, shaped as `SyncStates`; `TimelineStates::ended()`.
  - `Timeline::load_older(&self)`: starts one page of 50 events; does nothing while `older` is `Loading` or `Start`, or while `newest` is not `Loaded`.

- [ ] **Step 1: Write the failing tests** in `timeline.rs`:
  - `a_room_with_stored_events_is_loaded`: `states()` reaches `newest: Loaded, older: More`.
  - `an_empty_room_loads_one_page_then_is_at_its_start`: a room synced with no events and `/messages` answering an empty chunk with no `end` reaches `newest: Loaded, older: Start` with no rows.
  - `load_older_puts_rows_above`: with `/messages` answering two older events, `load_older()` passes through `older: Loading` and the batch inserts the two rows before the row held; indexes of the inserts are below the held row's.
  - `the_first_event_is_the_start`: a `/messages` answer with no `end` leaves `older: Start`, and a further `load_older()` sends no request (`MessagesAnswer`'s request count is unchanged).
  - `a_refused_page_is_failed_then_clears`: `refuse("M_FORBIDDEN", "You are not in this room")` gives `older: Failed(LoadError::Refused(r))` with that code and text; after `set(..)` and advancing paused time past the first backoff, `older` leaves `Failed` and the rows arrive.
  - `an_unreachable_server_is_couldnt_reach`: with the mock server dropped, `load_older()` gives `older: Failed(LoadError::CouldntReach(_))`.
  - `a_second_load_older_while_one_runs_sends_one_request`: hold the `/messages` response (`HeldResponse`), call `load_older()` twice, release: one request was answered.
- [ ] **Step 2:** Run. Expected: FAIL to compile.
- [ ] **Step 3:** Implement. `newest` is `Loaded` once `build` returns and either an event item exists or one `paginate_backwards(50)` has returned; a `true` result sets `older: Start`. A failed build or page sets `Failed` and the task sleeps `retry.rs`'s next delay and tries again while the handle is held; the state changes only when a try works.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** `mise run check`. Expected: exit 0.
- [ ] **Step 6:** Commit: `feat(core): a timeline's load state and older pages`.

### Task 5: The words

**Files:**
- Modify: `crates/loaf-desktop/src/messages.rs`, `crates/loaf-desktop/Cargo.toml` (`chrono = { version = "0.4.45", default-features = false, features = ["clock"] }`)

**Interfaces:**
- Produces:
  - `pub const NO_MESSAGES_YET: &str = "No messages yet.";`, `pub const LOADING_OLDER_MESSAGES: &str = "loading older messages";`
  - `pub fn clock_time(sent: Timestamp) -> String` (local zone) over `fn twelve_hour(hour: u32, minute: u32) -> String`.
  - `pub fn today() -> Date`; `pub fn day_label(day: Date, today: Date) -> String`.
  - `pub fn emote(name: &str, action: &str) -> String` ("Mika waves").
  - `pub fn couldnt_load_messages(server: &str, error: &LoadError) -> String`, `pub fn couldnt_load_older_messages(server: &str, error: &LoadError) -> String`: "Couldn't load messages: can't reach loaf.moe.", "Couldn't load messages: loaf.moe answered M_FORBIDDEN: You are not in this room.", and for `Sdk` "Couldn't load messages: {message}." The older form says "older messages".

- [ ] **Step 1: Write the failing tests:**
  - `twelve_hour_wraps_noon_and_midnight`: `(0, 5)` is "12:05 AM", `(12, 0)` is "12:00 PM", `(9, 12)` is "9:12 AM", `(21, 48)` is "9:48 PM".
  - `a_day_reads_today_yesterday_or_its_date`: with today `2026-12-19`: the 19th is "Today", the 18th "Yesterday", the 10th "Dec 10, 2026"; with today `2026-12-01`, `2026-11-30` is "Yesterday"; with today `2027-01-01`, `2026-12-31` is "Yesterday".
  - `a_load_error_names_its_cause`: each `LoadError` variant gives a different sentence, and the `Refused` one contains the code and the server's text passed in.
- [ ] **Step 2:** Run `mise exec -- cargo nextest run -p loaf-desktop messages`. Expected: FAIL.
- [ ] **Step 3:** Implement, using `chrono::NaiveDate` for "the day before today" and the month's short name.
- [ ] **Step 4:** Run. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(desktop): the words a channel's messages use`.

### Task 6: The loading loaf

**Files:**
- Create: `crates/loaf-desktop/src/ui/loading_loaf.rs`
- Modify: `crates/loaf-desktop/src/ui.rs` (module, and the gallery test's `DRAWN` list)

**Interfaces:**
- Produces: `LoadingLoaf::new(id: impl Into<ElementId>) -> Self` (the size the centred state uses, per `components/Motion/README.md`) and `.small()` (32px wide); `RenderOnce`.

- [ ] **Step 1:** Read `design-system/motion.md` ("the loading loaf") and `components/Motion/README.md` and `preview.html` for the animation: what moves, `duration-proof`, and what reduced motion shows.
- [ ] **Step 2: Write the failing tests:** `the_small_loaf_is_32_wide` (bounds of the drawn mark), and `reduced_motion_holds_the_loaf_still` (with `ui/motion/reduced` set, two frames a `DURATION_PROOF` apart draw the same bounds and opacity).
- [ ] **Step 3:** Run. Expected: FAIL to compile.
- [ ] **Step 4:** Implement on `Logo::mark()` and `ui/motion`'s `Transition`/`Timing`.
- [ ] **Step 5:** Run. Expected: PASS. Add it to the gallery so `renders_light` and `renders_dark` draw it.
- [ ] **Step 6:** Commit: `feat(desktop): the loading loaf`.

### Task 7: The Message component

**Files:**
- Create: `crates/loaf-desktop/src/ui/message.rs`
- Modify: `crates/loaf-desktop/src/ui.rs`

**Interfaces:**
- Produces (each `RenderOnce`, each taking an element id for its selectable text):
  - `MessageRow::lead(id, person_id, name, time, body: MessageBody)` and `MessageRow::continued(id, body: MessageBody)`.
  - `MessageBody::{Text(SharedString), RawJson(SharedString)}`.
  - `EmoteRow::new(id, line: SharedString)`.
  - `DayLabel::new(label: SharedString)`.
  - `LoadNotice::loading(label: SharedString)` (small loaf and label), `LoadNotice::failed(sentence: SharedString)` (alert icon and sentence, `caption`), and `.centred()` for the pane-centre form (`body`, and the loaf with no label).
- Values, from the Message spec: avatar 40px; name `TitleSm` ink; time `Caption` muted, `space-2` after the name; text `Body` in `Tone::Body`; `space-3` avatar to text; `space-4` at each side; `space-4` above a lead, an emote and a day label; `space-1` under a continued message; continued and emote text start at `space-4 + 40px + space-3`; hover fill `surface_sunken` full width, at once; raw JSON `Code` in `Tone::Body` on `danger_soft` with `radius-lg`, padding `space-2`/`space-3`, led by `IconName::CircleAlert` at `icon-sm` in `danger`; emote Lora italic weight 500, 15px on 22px, `Tone::Muted`; day label `Eyebrow` muted with a `border` hairline to the right edge.

- [ ] **Step 1: Write the failing tests** (gpui visual tests, as `ui/row_list.rs`'s):
  - `a_continued_messages_text_lines_up_under_a_leads`: the left edge of a continued row's text equals a lead row's text left edge; an emote's too.
  - `a_long_word_wraps_inside_the_row`: a 400-character unbroken word in a 480px-wide row gives a row no wider than 480px and taller than one line; the same for raw JSON.
  - `hovering_a_row_fills_its_whole_width`: after a mouse move over a lead row, the row's background is `surface_sunken` and its bounds span the container's width.
  - `dragging_across_a_message_selects_its_words`: as `selectable_text.rs`'s test, on a lead row's text.
- [ ] **Step 2:** Run. Expected: FAIL to compile.
- [ ] **Step 3:** Implement with `Avatar::person`, `Text`, `SelectableText`, gpui-component's `Icon`. The emote's face is set in this file from `fonts::DISPLAY`, italic, weight 500.
- [ ] **Step 4:** Run. Expected: PASS. Add a lead, a continued, an emote, a day label and a raw block to the gallery.
- [ ] **Step 5:** Commit: `feat(desktop): the Message component`.

### Task 8: The message list

**Files:**
- Create: `crates/loaf-desktop/src/ui/message_list.rs`
- Modify: `crates/loaf-desktop/src/ui.rs`

**Interfaces:**
- Consumes: gpui-component's `MessageScroller`, `MessageScrollerState`.
- Produces:
  - `MessageListState::new(cx: &mut Context<Self>) -> Self`.
  - `MessageListState::apply(&mut self, change: ListChange, cx)` with `ListChange::{Insert { index: usize }, Remove { index: usize }, Set { index: usize }, Reset { count: usize }}`: splices one row in or out, or remeasures one.
  - `MessageListState::is_top_in_view(&self) -> bool`; the state notifies its observers when this changes.
  - `MessageList::new(id, state: &Entity<MessageListState>, row: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static)` and `.above(element: impl IntoElement)` for the slot over the first row; `RenderOnce`. Jump button off, scrollbar on, `space-4` under the last row.

- [ ] **Step 1: Write the failing tests** (a test view holding a `Vec<String>` of rows of differing heights):
  - `it_opens_at_its_end`: 200 rows in a 400px viewport: the last row's bottom is within the viewport.
  - `it_stays_at_its_end_as_a_row_arrives`: `Insert` at the end keeps the new last row in view.
  - `it_keeps_its_place_as_rows_arrive_above`: scrolled to the middle, three `Insert`s at index 0 leave the row that was at the top of the viewport at the same y.
  - `scrolled_up_it_stays_put_as_a_row_arrives_below`.
  - `the_top_coming_into_view_is_reported_once`: scrolling to the top flips `is_top_in_view` to true with one notification.
  - `a_short_list_has_its_top_in_view`: three rows report true without scrolling.
  - `two_hundred_rows_draw_only_what_fits`: the row closure runs for fewer than 60 rows.
- [ ] **Step 2:** Run. Expected: FAIL to compile.
- [ ] **Step 3:** Implement. The `above` element is row 0 of the scroller when present, so it scrolls with the list.
- [ ] **Step 4:** Run. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(desktop): the message list`.

### Task 9: The pane

**Files:**
- Create: `crates/loaf-desktop/src/features/shell/conversation.rs`, `crates/loaf-desktop/tests/integration/messages.rs`
- Modify: `crates/loaf-desktop/src/bridge.rs`, `crates/loaf-desktop/src/features/shell.rs`, `crates/loaf-desktop/tests/integration/main.rs`

**Interfaces:**
- Consumes: Tasks 3 to 8.
- Produces:
  - `Bridge::timeline_model(timeline: Timeline, cx: &mut App) -> Entity<TimelineModel>`; `TimelineModel::rows(&self) -> &[TimelineRow]`, `state(&self) -> Option<&TimelineState>` (`None` once ended), `load_older(&self)`; it emits `TimelineChange(Vec<ListChange>)` for each batch of rows (`impl EventEmitter<TimelineChange>`). It holds the `Timeline`.
  - `Conversation::new(rooms: &Rooms, room: RoomId, name: SharedString, lead: Lead, server: SharedString, cx: &mut Context<Self>) -> Self`; `Render`.
  - In `Shell`: `conversation: Option<Entity<Conversation>>`, opened and dropped by a `cx.observe(&column, ..)` on `RowListState::selection()`; the selected entry's `RowSpec` gives the name and lead, its key the room id.

- [ ] **Step 1: Write the failing integration tests** in `messages.rs`, on `channel_list.rs`'s fixture (`open_on_synced_server`, `open_loaf`) with `!general:example.org` holding events through Task 1's support:
  - `picking_a_channel_shows_its_messages`: click `general`; the pane shows the header with "general", a body text sent in the fixture, and no `messages::PICK_A_CHANNEL`.
  - `opening_another_space_shows_the_prompt_again`: then pick Home on the rail; the pane shows `messages::PICK_A_CONVERSATION`.
  - `picking_a_direct_message_shows_its_messages`: on Home, click a conversation row; the header shows the person's name.
  - `a_room_with_no_messages_says_so`: the pane shows `messages::NO_MESSAGES_YET`.
  - `a_page_that_fails_shows_why_and_recovers`: `/messages` refused with `M_FORBIDDEN`; scrolled to the top, the pane shows `messages::couldnt_load_older_messages(server, &error)` for that error; after `set(..)` and the backoff, the older rows show and the sentence is gone.
  - `bringing_the_top_into_view_loads_older_once`: with a held `/messages`, the label `messages::LOADING_OLDER_MESSAGES` shows and one request is waiting.
  - `switching_rooms_mid_load_shows_only_the_new_room`: hold `/messages` for `general`, click `welcome`, release: the pane shows `welcome`'s messages and none of `general`'s.
  - `a_sender_without_a_name_shows_their_local_part`: a message from `@nameless:example.org` whose member event has display name `"  "` shows "nameless".
  - `an_emote_reads_name_then_action`: shows `messages::emote("Mika", "waves")`.
- [ ] **Step 2:** Run `mise exec -- cargo nextest run -p loaf-desktop messages`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement.
  - The model's task awaits `rows.next()` and `states.next()`; each row batch maps `VectorDiff::{Insert, Remove, Set}` to `ListChange` and is emitted after the rows are applied.
  - `Conversation` subscribes to the model: it applies each `ListChange` to its `MessageListState`, shifted by one while the `above` slot is shown. It observes the list state and the model, and calls `load_older()` when `is_top_in_view()` and `older` is `More`.
  - Drawing by state, per the spec's "The pane (`features/shell/`)". A row maps to `MessageRow`, `EmoteRow` or `DayLabel`; ids come from the row's key.
  - A sender's shown name is their `name` trimmed when that is not empty, else their id's local part.
  - The server name is the one `Shell::unreachable_server` uses (`account.user().server_name()` when the sync state carries none).
- [ ] **Step 4:** Run. Expected: PASS.
- [ ] **Step 5:** `mise run check`. Expected: exit 0.
- [ ] **Step 6:** Commit: `feat(desktop): picking a channel shows its messages`.

### Task 10: The running app and the review

- [ ] **Step 1:** `pgrep -fl "Loaf Chat|loaf-desktop"`. If the installed app is running, stop and ask Chris to quit it: the debug build shares its data.
- [ ] **Step 2:** Run the debug build (`mise tasks` names the task). Chris signs in if needed; never type a password. Pick a channel with messages and take a screenshot in light and in dark; scroll up until older messages load and take one there.
- [ ] **Step 3:** Compare each screenshot with its board on the wires' Messages page and fix what differs.
- [ ] **Step 4:** Invoke `superpowers:requesting-code-review` over every commit on the branch since `ca1fc1c`. Check each finding against the source; fix the important ones test-first; have the fixes reviewed too. Two rounds, then stop.
- [ ] **Step 5:** `mise run check`. Expected: exit 0.
- [ ] **Step 6:** Move the Basecamp card (10623249174) no further than "In progress". Report: the commits, the screenshots, the review's outcome. Do not push or open a PR.
