# Sending Messages Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task, natively in one session. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person types a message in the open room, sends it, and sees it in the list as sending, sent or failed.

**Architecture:** Core's `Timeline` gains `send`, `send_again` and `delete` over matrix-sdk-ui's `Timeline::send` and the room's send queue; an unsent message is a row of the same list, carrying a `Delivery`. The desktop adds a `MessageBox` component on gpui-component's `Textarea`, two looks on the message row, and per-room drafts in the shell.

**Tech Stack:** matrix-sdk / matrix-sdk-ui 0.19.1, gpui-component 0.11.0, tokio, wiremock (`MatrixMockServer`).

**Spec:** `docs/superpowers/specs/2026-12-21-send-messages-design.md`

## Global Constraints

- No SDK type in core's public API; every SDK use for the timeline is in `crates/loaf-core/src/timeline/sdk.rs`.
- Features draw only with `ui/` components; every on-screen string is in `crates/loaf-desktop/src/messages.rs`.
- No `unwrap`/`expect`/`panic`, float arithmetic or `as` casts outside tests. Conversions are `From`.
- No test of a label, size or fixed sentence against its own literal.
- Core keeps no retry of its own: a row is failed when the SDK reports it (Chris, 2026-12-22). The box grows to 8 lines.
- Tests: `mise exec -- ~/.local/share/mise/installs/cargo-cargo-nextest/0.9.152/bin/cargo-nextest nextest run -p <crate> --features test-support -E 'test(<name>)'`; lint: `mise run lint`.
- Commit after each task, trailer `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

- A message sent before the room's timeline has opened: it is queued once the timeline opens, never dropped.
- `send_again` or `delete` pressed twice, or after the message went through: nothing is sent twice, and a message already sent or deleted answers `Gone`.
- A second message typed while the first is failed: it waits muted, and goes when the first is sent again or deleted.
- A message unsent at quit: its row is there, sending or failed, when the room is opened after a restart.
- A message of only spaces or blank lines: it sends as typed.

---

### Task 1: Core rows carry delivery

**Files:** modify `crates/loaf-core/src/timeline/rows.rs`, `timeline/sdk.rs`, `timeline.rs`; new `timeline/send.rs`; tests in `crates/loaf-core/tests/integration/timeline.rs`, mock in `src/test_support.rs`.

**Produces:**

```rust
// timeline/send.rs
pub enum Delivery { Sent(EventId), Sending(Unsent), Failed(Unsent, SendError) }
pub struct Unsent(/* the transaction id */);   // Unsent::as_str()
pub enum SendError { CouldntReach(Unreachable), Refused(Refusal), Sdk { message: String } }
pub enum QueueError { Ended, Gone, Sdk { message: String } }
// rows.rs: Message { delivery: Delivery, sender, sent, place, content }  (the `id` field goes)
// Message::id(&self) -> &str : the event id, or the transaction id while unsent
// RowKey::Unsent(Unsent) beside RowKey::Event(EventId)
impl Timeline { pub async fn send(&self, text: &str) -> Result<(), QueueError>; }
// test_support: mount_sends(server, room) -> SendAnswer { accept(event_id), refuse(errcode, error), fail_with_status(status), answered() }
```

- `sdk.rs`: `event_of` keeps a local item (no event id, no JSON) when it is an `m.text`, with its `transaction_id` and `send_state`. `LiveTimeline::send(text)` calls `Timeline::send(RoomMessageEventContent::text_plain(text).into())`. `From<&matrix_sdk::Error> for SendError` reuses the `Unreachable`/`Refusal` conversions.
- `Timeline` reaches the built `LiveTimeline` through a `watch` in `Shared` that `follow` fills; `send` waits for it, and answers `Ended` once the timeline is dropped.
- A failure that can be retried shows as `Failed(CouldntReach)`.

- [ ] Tests first (each seen failing): `a_sent_message_is_sending_then_sent` (row `Sending` at once with the typed body; after `accept("$sent")` and the sync echo, one row, `Sent("$sent")`); `a_refused_send_is_failed_with_the_servers_answer` (`Failed(_, Refused)` holding `M_FORBIDDEN` and its text); `a_sent_message_continues_the_accounts_run`; `a_message_of_spaces_is_sent_as_typed` (request body `"   "`); `a_message_sent_before_the_timeline_opens_is_queued` (with `break_timelines`, then `mend_timelines`); `sending_on_a_dropped_timeline_says_it_ended`.
- [ ] Implement, run the timeline tests, commit.

### Task 2: Send again, delete

**Files:** `timeline/send.rs`, `timeline.rs`, `timeline/sdk.rs`, tests as above.

**Produces:**

```rust
impl Timeline {
    pub async fn send_again(&self, unsent: &Unsent) -> Result<(), QueueError>;
    pub async fn delete(&self, unsent: &Unsent) -> Result<(), QueueError>;
}
```

- `sdk.rs`: `LiveTimeline::resume_sending()` (`room.send_queue().set_enabled(true)`), `send_again(txn)` (finds the item by transaction id, `unwedge` when wedged, then resume), `delete(txn)` (`abort`, then resume). No item for the id, or `abort` answering `false`: `Gone`.
- Opening a timeline turns its room's queue on, and a session has the SDK send what an earlier run left unsent (`respawn_tasks_for_rooms_with_unsent_requests`).

- [ ] Tests first: `a_send_the_server_doesnt_answer_is_failed`; `a_message_that_went_unanswered_is_sent_when_its_room_is_opened_again`; `a_message_unsent_at_quit_is_sent_at_the_next_launch`; `sending_again_sends_a_failed_message`; `deleting_a_failed_message_removes_its_row_and_sends_the_one_behind`; `a_second_message_waits_behind_a_failed_one`; `sending_again_or_deleting_a_sent_message_says_it_is_gone`; `an_unsent_message_is_there_after_a_restart`.
- [ ] Implement, run, commit. Update the spec's Core section where the build differs.

### Task 3: Desktop components

**Files:** new `crates/loaf-desktop/src/ui/message_box.rs`; modify `ui/message.rs`, `ui.rs`, `messages.rs`.

**Produces:**

```rust
// ui/message_box.rs
MessageBox::new(state: &Entity<TextareaState>) -> Self
    .on_send(impl Fn(&mut Window, &mut App) + 'static)   // the send button
    .error(Option<SharedString>)                         // a line under the box
MessageBox::state(placeholder, window, cx) -> TextareaState // auto_grow(1, 8), submit_on_enter(true)
// ui/message.rs
MessageRow::sending(self) -> Self
MessageRow::failed(self, sentence, on_send_again, on_delete) -> Self
// messages.rs
message_placeholder(name: &str) -> String; couldnt_send(server: &str, error: &SendError) -> String;
couldnt_queue(error: &QueueError) -> String; SEND_AGAIN, DELETE, SEND
```

Debug labels: `message box`, `button send`, `button try again {id}`, `button delete {id}`, `message-failed {id}`, `message-sending {id}`. Looks follow the design system's message box spec when it lands; until then the Input's field rules and `danger-soft` with `radius-lg`.

- [ ] Tests first: the send button is disabled on an empty box and enabled after typing; pressing it calls `on_send`; a sending row carries its label and a failed row shows its sentence and both buttons, each calling its closure; `couldnt_send` names the server and the refusal's code (worked out from inputs).
- [ ] Implement, run `-E 'test(ui::)'`, commit.

### Task 4: The pane and drafts

**Files:** modify `crates/loaf-desktop/src/bridge.rs`, `features/shell/conversation.rs`, `features/shell.rs`; tests in `crates/loaf-desktop/tests/integration/messages.rs`.

- `ObservedTimeline` gains `send(text, cx) -> Task<Result<(), QueueError>>`, `send_again(&Unsent, cx)`, `delete(&Unsent, cx)`.
- `Conversation` holds the box's `TextareaState`, draws `MessageBox` under the list, and on `InputEvent::PressEnter` without shift or on the button: when the text isn't empty, sends it, empties the box and scrolls the list to its end. A `QueueError` from `send` puts the text back and shows `couldnt_queue` under the box. Opening focuses the box. `Conversation::draft(&self, cx) -> String`.
- `Shell` keeps `drafts: HashMap<RoomId, String>`: it stores the closing conversation's draft and hands the opening one its own.

- [ ] Tests first: `typing_and_pressing_enter_sends_the_message` (row appears, box empty); `shift_enter_adds_a_line`; `enter_on_an_empty_box_sends_nothing` (the mock answered 0); `a_refused_message_shows_why_with_both_buttons`, then `try again` sends it and `delete` removes it; `a_draft_is_kept_per_room`.
- [ ] Implement, run the desktop suite, commit.

### Task 5: Gate, app check, review

- [ ] `mise run lint` and the whole workspace's tests.
- [ ] Run the debug app (after `pgrep`), screenshots of a typed and a sent message; a real send only into a room Chris names.
- [ ] `superpowers:requesting-code-review` over every commit; fix findings; spec current.
