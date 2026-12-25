# Voice channels, displayed

Date: 2026-12-22
Status: waiting on Chris's approval
Wires: the "Voice channels" page of the Loaf Chat wires canvas
(https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf), approved by Chris
2026-12-22: VoiceColumn, VoicePane, VoicePaneEmpty and VoiceMany, each light
and dark
Component specs: List row (voice channel, people under a row) and People
grid, in the Loaf design system
(https://claude.ai/artifact/VLqWvdRRxLSKTmU7Gy7Bkx)
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10629185689

## Why

The channel column lists every room as a text channel. A voice channel looks
like any other room, and nothing says who is talking in it. This slice shows
voice channels as voice channels, with the people in each call.

## Goals

- A voice channel's row leads with the speaker icon, in a space and on Home.
- The people in a voice channel's call are listed under its row, and change
  as people join and leave.
- Picking a joined voice channel shows a voice pane: who is in the call, or
  that nobody is.
- `loaf-core` reports a room's kind and the people in its call on the
  `Channel` it already reports.

## Non-goals

- Joining or leaving a call, audio, video, screen sharing, call controls.
- A voice channel's messages (its room has a timeline; this slice doesn't
  show it).
- Who is in the call of a channel the account hasn't joined.
- Speaking, muted or video state per person; how long a call has run.
- Calls in text channels and direct messages (a MatrixRTC call can run in
  any room; only voice channels show one here).
- Avatar pictures: initials, as everywhere else.
- Creating a voice channel, or turning a room into one.
- The iOS app.

## Anti-goals

- A control that looks like it joins a call and does nothing.
- A person shown in a call they have left, or whose membership has run out.
- Call rules in the desktop app: which memberships count, one row per
  person, their order.
- An SDK type in core's public API.

## Constraints

- `CLAUDE.md`'s design rules, `docs/rust-style.md`, the workspace lints.
- matrix-sdk and matrix-sdk-ui stay at 0.19.1, gpui-component at 0.11.0.
- Only what the wires show is built.
- The message pane and the timeline's send path belong to the "send
  messages" slice in progress; this slice leaves them as they are.

## What makes a room a voice channel

- **MSC3417 (call rooms).** A room whose `m.room.create` event has the type
  `org.matrix.msc3417.call` is a call room. The MSC is unmerged, so that
  unstable id is the only one. The homeserver needs to support nothing: a
  room's type is free text to it.
- **MSC4143 (MatrixRTC) with MSC3401's member event.** Each device in a call
  holds an `org.matrix.msc3401.call.member` state event in the room, with an
  expiry. A membership with application `m.call` and scope `m.room` is in the
  room's call. No server support is needed to read them.

### What is already there

- `matrix_sdk::Room::is_call()` and `room_type()` for joined rooms;
  `SpaceRoom::room_type` for a space's children, joined or not (the server's
  hierarchy answer carries it).
- `RoomListService` asks sync for every room's call member state
  (`StateEventType::CallMember, "*"` in its required state), so the
  memberships of every joined room are already in the store.
- `Room::active_room_call_participants()`: the user ids in the room's call,
  oldest membership first, expired ones left out when it is read, a person
  once per device.
- `Room::subscribe_info()`: a room's info as it changes, call memberships
  included.
- gpui-kit-assets ships Lucide's `volume-2`.

Ours is the gap: the kind and the people on `Channel`; one row per person
with a name; publishing again when a membership runs out, which no sync
announces; and drawing it.

## Approaches

1. **Kind on the channel (picked).** `Channel` gains a kind: text, or voice
   holding the people in its call. The lists that carry `Channel` already (a
   space's rows, Home's rooms) carry it, and a person joining arrives as an
   update to that row. The column and the pane read one value. Core watches
   each listed voice room.
2. **A separate call list.** `Channel` says only text or voice;
   `rooms.call(room)` is a live list of people. Smaller rows; the app holds
   a subscription per voice row on screen and one for the pane.
3. **People as rows from core.** Each person is a row of the space's list.
   Home's list is a `LiveList<Channel>` and would need a row type for this
   alone. Dropped.

Chris picked 1.

## What the user sees

Decided by Chris, in his answers and on the wires:

- **Voice row.** A voice channel's row is a text channel's with Lucide
  `volume-2` at `icon-sm` where the hash is. In a space it sits in the SDK's
  order among the other channels; on Home it sits in "rooms" by name.
- **People under the row.** One Nested Muted List row per person in the
  call (`ink-muted` text, no hover, no focus, not pressable), led by their
  24px round avatar with one initial in its own colours, then their display
  name (their user id's local part when they have none). A person on two
  devices shows once. Order: who joined first. Nobody in the call: nothing
  under the row.
- **At most eight people under a row.** With more in the call, the first
  eight are followed by one more Nested Muted row with no avatar, its text
  lined up with the names above: "4 more", the count of the rest.
- **Not joined.** A muted row with the speaker icon and the disabled join
  icon, no people, not pickable: the rule unjoined text channels have.
- **Picking a joined voice row** selects it and shows the voice pane.
  - Its header is the message pane's (52px, icon then `title-md` name) with
    `volume-2` at `icon-md`.
  - Under it, the design system's People grid: each person a 72px round
    avatar (two initials) with their name under it in `title-sm` / `ink`,
    one line, ending in an ellipsis past 88px; `space-2` between avatar and
    name, `space-8` between people across and down and around the grid.
    People sit side by side, centred in the pane across and down, wrapping
    to a new centred line. Everyone in the call is shown, in join order;
    past the pane's height the grid starts at the top and scrolls. A person
    has no hover, focus or press.
  - Nobody in the call: "Nobody is in this call." in `body` / `ink-muted`,
    centred in the pane, as "No messages yet." is.
  - No button, no messages. The pane follows the call as it changes.

## Core

`Channel` holds a kind in place of its `joined` flag:

```rust
pub struct Channel { pub id: RoomId, pub name: String, pub kind: ChannelKind }

pub enum ChannelKind {
    /// A room people write in.
    Text { joined: bool },
    /// A room people talk in (MSC3417) that the account is in, with the
    /// people in its call.
    Voice { in_call: Vec<Participant> },
    /// A room people talk in that the account isn't in, whose call it
    /// can't see.
    UnjoinedVoice,
}

pub struct Participant { pub user: UserId, pub name: String }
```

- The kind is decided once, where the SDK's room becomes a `Channel`:
  `RoomType::Call` is `Voice` when the account is in it and `UnjoinedVoice`
  when it isn't, everything else `Text`.
- `Channel::is_joined` says whether the account is in the room, and
  `Channel::in_call` gives the people in its call, `None` for a text
  channel and for a voice channel the account isn't in. Only a voice
  channel the account is in can hold people.
- `in_call` is the SDK's participants with each person kept at their first
  membership.
- Rows kept by a build from before the kind don't read; a space shows no
  rows from the last start until its first load, which keeps them again.
- A person's name is their display name in the room, read from the store
  (`Room::get_member_no_sync`). Sync sends a room's member events only for
  people whose events are in the timeline it returns
  (`RoomMember, "$LAZY"`), so someone already in a call when the app starts
  can be missing. For a person the store doesn't have, core has the SDK
  load the room's members (`Room::sync_members`), which asks the server
  once and keeps them in the store; a room whose members are loaded
  (`Room::are_members_synced`) isn't asked again. The load runs beside the
  list, which keeps following its rooms meanwhile and publishes again when
  the members arrive. It runs only for a list the app holds, so only for
  names on screen. Dropping a space's list stops a load under way; one
  for Home, whose lists are followed all session, finishes.
  While it hasn't answered, or when it fails (logged), the person shows
  their user id's local part. A room whose load failed is asked again when
  sync next touches that room, and by nothing else: another room's call, a
  membership running out and Home's other rooms don't ask.
- A room's call is read from the store when the list first shows it, and
  again only when sync touches that room, its members have loaded, or one
  of its memberships has run out. A list that shows other voice rooms than
  before watches the new set and reads every call again.
- A membership's expiry is read from its call member event; the list looks
  again 50 ms after the earliest one, when the SDK has dropped it.
- Only what is on screen is watched.
  - A space's list is followed while the app holds it, and the app holds
    the open space's only. Watching its voice rooms, the expiry timer and
    the name lookups run inside that, and stop with it.
  - The pass that keeps every space's rows for an offline start reads each
    channel's kind and nothing about its call.
  - Home's lists are followed for the whole session, as the channel list
    built them. Who is in a Home voice room's call is read from the store
    as it changes, which costs no request. Loading a room's members for a
    missing name happens only while the app holds Home's rooms list, which
    it does while Home is open; a list taken up later asks then.
- A space's list and Home's list publish again when a listed voice room's
  call changes, when the earliest membership among them runs out, and when
  sync delivers a member event for a listed voice room, so a person who
  changes their name mid-call shows the new one.
- The rows a space keeps for an offline start keep each channel's kind and
  no people: who was in a call when the app last ran is not shown as now.
- Direct messages stay as they are: a `DirectRow` has no kind, so a call
  room that is a direct message or has no name shows on Home as a
  conversation.
- The voice pane reads the picked `Channel` from the list the column shows.
  Core opens nothing for it: no timeline, no room subscription.

## Desktop

- `features/shell/channel_column.rs`: a channel's row takes its lead icon
  from its kind. A voice channel's people follow it as Nested Muted rows,
  the first eight, then the "N more" row when there are more. That limit is
  the column's; core reports everyone.
- `features/shell/`: the voice pane (header, then the People grid). The
  shell shows it for a picked voice channel and the message pane for
  everything else.
- `ui/`: the List row takes an avatar lead on a Nested row and a blank
  24px lead (the "N more" row), and a Muted row with no join control; a new
  People grid component with its empty line (the Avatar already has the
  72px size); the pane header takes the speaker icon.
- `messages.rs`: "Nobody is in this call." and the "N more" line.

## Tests

- **Core, pure:** the people of a call from memberships (one per person,
  oldest first, the name fallback); kind from room type; the wait to the
  earliest expiry; updates a list fell behind on still count as a change.
- **Core, on `MatrixMockServer`:** a call room in a space is `Voice`, joined
  and not; a call room on Home is `Voice`; a member event arriving adds the
  person to the published row; one emptied removes them; a person in the call changing their name
  changes the published row; a person whose member event sync delivered asks the server nothing; a
  missing name loads the room's members once, and a second lookup asks
  nothing; members that won't load leave the local part and are asked for
  again; signing out while members load ends the list; a room in two
  categories holds its people under both; a Home voice room with a missing
  name asks nothing until Home's rooms list is held, and nothing after it
  is dropped; a membership
  running out removes them with no sync; cached rows come back with no
  people.
- **Desktop, unit:** a voice channel's entries (icon, people nested, none
  for an unjoined one; eight people show eight; twelve show eight and
  "4 more"); a person's row is no room to open; the room a voice row's key
  opens.
- **Desktop, `TestAppContext`:** picking a voice row shows the voice pane
  with its people, and the empty line with none; picking a text row still
  shows messages; a person joining shows in the column and the pane; a
  person's row and an unjoined voice channel can't be picked; leaving the
  open voice channel closes the pane; twelve people are all in the pane.
- By running the app: a real voice channel on macOS, both appearances.

## MSCs

`docs/mscs.md` gains MSC3417 (call rooms) and MSC4143 with MSC3401's member
event (who is in a call), neither required of the homeserver.

## Left to the builder

- Module layout and private names in `loaf-core`.
- How core watches listed voice rooms (the SDK's `subscribe_info`, or the
  room list's own entry updates where they already fire).
- What the new `ui/` pieces build on (the People grid's scrolling is
  likely gpui's own overflow scroll; it holds a call's people, not
  thousands of rows).

## Calls made while writing this

Marked so Chris can overrule them:

- Only `org.matrix.msc3417.call` makes a voice channel (what the SDK
  reads). The Dart app also accepted a bare `m.call`, which no MSC defines.
- Cached rows carry no people.
- A person with no display name shows their user id's local part.
- The voice pane closes as the message pane does when its row leaves the
  column, and also when the row stays and the account is no longer in the
  room.
- Names come from the store; the room's member list is loaded only for a
  name the store lacks, in a list on screen. Until it answers a person
  shows their local part.
- A membership running out is caught by one timer per list, set to the
  earliest expiry among its voice rooms.
- A call room that is a direct message shows as a direct message.
