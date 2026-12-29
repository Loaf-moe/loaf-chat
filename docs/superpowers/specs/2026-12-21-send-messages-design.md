# Sending messages

Date: 2026-12-21
Status: approved by Chris, 2026-12-22
Builds on: [Messages in a channel](2026-12-19-channel-messages-design.md)
Wires: the `SendEmpty`, `SendTyped`, `SendLong`, `SendSending`,
`SendFailed`, `SendBoxError` and `SendDirect` boards on the Messages page
of the Loaf Chat wires canvas, approved by Chris on 2026-12-22.
Look: the design system's Message box and Message (Sending, Failed)
specs, approved by Chris on 2026-12-22.

## Why

The desktop app shows a room's messages and nothing can be said from it.
This slice adds the message box, so a person can type a message in the
open room, send it, and see it in the list.

## Goals

- A message box under the open room's messages sends what was typed into
  the room.
- The message shows in the list at once, and shows whether it is still
  sending or failed.
- A failed message can be sent again or deleted.

## Non-goals

- Markdown, `/me` and other commands: what was typed is sent as written.
- Editing or deleting a message the server has accepted. Replies,
  reactions, mentions, attachments, typing notices.
- Reading a room's permissions. A room the account may not post in
  refuses the message, which then shows as failed with the server's
  reason.
- Drafts kept across restarts.
- The iOS app.

## What Chris decided

- **The box:** a field across the pane under the messages, with the
  send button inside it at its bottom right. It grows with its lines to
  eight, then scrolls inside itself. The send button is disabled while
  the box is empty. Its placeholder is "write to #general" in a channel
  and "write to Mika" in a direct message.
- **The box's error:** a message that can't be queued at all stays in
  the box, with one line under it naming what failed.
- **Keys:** Enter sends. Shift+Enter adds a line.
- **What is sent:** exactly what was typed, as plain text (`m.text`).
  Only a truly empty box can't send; spaces and blank lines send.
- **Sending:** the message appears at the bottom of the list at once,
  its text in `ink-muted`, and turns to its usual ink when the server
  accepts it.
- **The server can't be reached:** the SDK's own behaviour, with
  nothing of ours around it (2026-12-22, replacing an earlier pick of
  15 seconds of retries by loaf). The SDK makes its three quick tries,
  then the message is failed.
- **Failed:** the row gets the `danger-soft` fill across its full
  width, one sentence naming what failed, a "try again" button and a
  "delete" button.
- **Drafts:** each room keeps what was typed in its box, and a reply
  being written, for as long as the app runs.
- **Component:** the design system's own session adds the message box.

## Calls made while writing this

Marked so Chris can overrule them:

- The failed sentence reads "Couldn't send: can't reach loaf.moe." or
  "Couldn't send: loaf.moe answered M_FORBIDDEN: You can't post here."
- Messages sent after a failed one in the same room stay muted until the
  failed one is sent again or deleted: the SDK sends a room's messages in
  order.
- Opening a room puts the cursor in its box. Sending empties the box and
  scrolls the list to the newest message.
- A message still unsent when the app quits is sent at the next launch:
  the SDK's queue is stored.
- "try again" on a message brings back its muted look while the SDK
  tries it again.

## Approaches

1. **Unsent messages are rows of the timeline (picked).** Core adds
   `send` to `Timeline`, and a message row says whether it is sent,
   sending or failed. The SDK already puts unsent messages in the
   timeline in order and swaps each for the server's event, so runs and
   day labels work as they do.
2. **The app keeps its own list of unsent messages.** Core is smaller;
   order, runs and the swap are written in the app, and again on iOS.
3. **Send is one request with a result, with no queue.** Least code; a
   message typed offline is lost, and the SDK's ordering is bypassed.

### What is already there

- **matrix-sdk-ui's `Timeline::send`** queues a message on the room's
  send queue and returns once it is stored. The timeline then holds a
  local item for it with a send state (`EventSendState`: not sent yet,
  failed with the error and whether it can be retried, sent) and a
  `SendHandle` (`abort`, `unwedge`). The queue encrypts where the room
  does, keeps order, survives a restart, and is on by default. A failure
  that can be retried turns the room's queue off
  (`RoomSendQueue::set_enabled` turns it on again).
- **gpui-component's `Textarea`** over `TextareaState`: `auto_grow(min,
  max)`, `submit_on_enter(true)` (Enter emits `InputEvent::PressEnter`,
  Shift+Enter adds a line), `placeholder`, `set_value`.
- **Core's `Unreachable` and `Refusal`**, and the timeline's rows,
  reconcile and bridge from the slice below.
- **Desktop `ui/`**: `IconButton`, `Button`, the Message rows.

Our code is the gap: `send`, the row's delivery state and its error,
the message box component, the failed look, and the drafts.

## Core

In `timeline`, with every SDK type kept inside `timeline/sdk.rs`.

- `Timeline::send(text)`: queues `text` for the room. It fails with a
  `QueueError` when the message couldn't be queued at all: `Ended` (the
  timeline's account signed out), `Gone` (the message is no longer in
  the queue) or `Sdk { message }`.
- `send`, `send_again` and `delete` are asks handed to the timeline's
  own task over a channel, each answered once the SDK has answered. The
  SDK's send future is too large for callers to await directly.
- A `Message` row carries its delivery:

  ```rust
  pub enum Delivery {
      /// The server holds it.
      Sent(EventId),
      /// Queued or on its way; `unsent` names it until it is sent.
      Sending(Unsent),
      /// It didn't go; it stays in the queue until sent again or deleted.
      Failed(Unsent, SendError),
  }
  ```

  `Unsent` can only be had from a row that is sending or failed, and is
  what `Timeline::send_again(&Unsent)` and `Timeline::delete(&Unsent)`
  take. A message whose row has since been sent or deleted answers with
  an error saying so.
- A row keeps its place when the server accepts it. Its key changes
  once, from the message's transaction id to its event id, so the list
  reports a remove and an insert at the same index. The SDK drops the
  transaction id at that swap.
- Unsent rows are text messages only: text is all this slice sends.
- `SendError`: `CouldntReach(Unreachable)`, `Refused(Refusal)`,
  `Sdk { message }`, built by `From` on the SDK's errors.
- A row is `Sending` until the SDK reports the send failed, and then
  `Failed` with the SDK's error. The SDK tries a request three times
  before it reports. Core keeps no timer and no retry of its own.
- Opening a room's timeline turns its queue on, so a message that
  failed unanswered while another room was open is tried again.
- At launch core has the SDK send every room's stored unsent messages,
  whether or not the room is opened.
- A failed message found in the queue after a restart carries
  `SendError::Sdk` with the stored error text: the SDK stores the text
  only.
- `send_again` clears the failure and turns the queue on; `delete`
  removes the message from the queue and turns the queue on, so the
  messages behind it go.

## Desktop

- **`ui/message_box`**: the design system's message box, built on
  gpui-component's `Textarea`, with the send `IconButton`. It reports a
  send when Enter or the button is pressed on a box that isn't empty.
  The editor hands on an Enter that adds no line, and the box answers
  it, so the Enter never reaches the text. Enter with Cmd or Ctrl held
  sends too. Focus follows the design system's field rule
  (version 1797998915-fd14, approved by Chris on 2026-12-23): no ring;
  the edge turns `focus` and a 3px glow of `focus` at 22% sits around
  the field, touching the edge, its corner the field's plus 3px. Input
  draws the same. The glow is an element over the field, since a GPUI
  spread shadow keeps the field's own corner.
- **`ui/message`**: a message row takes its delivery: usual, muted, or
  failed with the sentence and the two buttons, on the error fill. A
  click on either button runs the row's one handler with a `Remedy`
  (`SendAgain` or `Delete`).
- **`ui/alert_line`**: the alert icon and a `danger` sentence, which a
  failed row and the line under a field both draw.
- **`features/shell/conversation`**: the box under the list, focused
  when the room opens. A send calls `Timeline::send`, empties the box
  and scrolls to the end. The two buttons call `send_again` and
  `delete`. When the queue's store fails (`QueueError::Sdk`), the line
  under the box says so: "Couldn't send: …" for a send or a send again,
  "Couldn't delete: …" for a delete, and a message the queue didn't
  take is back in the box, on a line of its own under anything typed since. `Ended` and
  `Gone` say nothing there: a timeline that ended may have stored the
  message, and a message already sent or deleted shows so in its row.
  The line clears at the next send, send again or delete. The box sends
  from the moment the room is picked: core holds a message sent before
  the room's timeline has opened and queues it once it has. While the
  store can't open the timeline, that message has no row, and leaving
  the room drops it.
- **`features/shell/room`**: `Room` is the open room as its row lists
  it (id, `RoomKind`, name, lead) and gives the box's placeholder. The
  pane knows a channel from a conversation by the list its row came
  from.
- **Drafts**: the shell keeps each room's unsent text and reply while it
  runs, and hands them to the room's box when the room opens, with the
  cursor after the text.
- **`messages.rs`**: the placeholders (`channel_placeholder(name)` with
  the hash, `conversation_placeholder(name)` as the row shows it),
  `couldnt_send(server, &SendError)`, `couldnt_queue(cause)`,
  `couldnt_delete(cause)`, the two button labels and the send button's
  label.

## Tests

Core, against the mock server:

- A sent message is a `Sending` row at once and `Sent` once the server
  answers, at the same place.
- A refused send is `Failed(Refused)` holding the server's code and text.
- A send the server doesn't answer is `Failed(CouldntReach)`. It is
  sent when its room is opened again, and at the next launch.
- `send_again` sends a failed message; `delete` removes its row and lets
  the message behind it go.
- A second message waits behind a failed one.
- `send_again` and `delete` on a message already sent say so.
- A sent message continues the run of the account's message above it.

Desktop:

- Enter on typed text sends it and empties the box; Shift+Enter adds a
  line; Enter and the button do nothing on an empty box.
- A sending row draws muted, a failed row draws its sentence and
  buttons, and each button calls its action.
- Text typed in one room is there when the room is opened again, and
  another room's box doesn't show it.
- A message the queue's store won't take is back in the box with the
  reason under it, and so do a send again and a delete it won't do.
  Core's test build can make the store refuse (`break_sends`,
  `mend_sends`), as it can for opening a timeline; both break a `Seam`
  of the store (`Seam::Sends`, `Seam::Timelines`).
- A message sent while the room's timeline is still opening goes once
  it has opened.
- A message is queued in a room whose first page of messages didn't
  load (core).

No test checks a label or a fixed sentence against its own text.

## Left to the builder

- Names and module layout, within the shapes above.
- Pixel values the component spec doesn't fix.
