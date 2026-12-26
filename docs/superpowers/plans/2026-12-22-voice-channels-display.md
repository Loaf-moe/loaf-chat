# Voice Channels, Displayed: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task, natively in the session. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A voice channel shows in the desktop channel column with the speaker icon and the people in its call, and picking it shows a voice pane listing them.

**Architecture:** `loaf-core`'s `Channel` gains a `kind`; a voice channel's kind holds the people in its call. The task that follows a held list (a space's, or Home's) fills the people from the SDK's stored call memberships, publishes again when a listed voice room syncs or a membership runs out, and loads a room's members only for a name the store lacks. The desktop column turns a voice channel into a speaker row plus nested person rows, and the shell shows a People grid pane for a picked voice row.

**Tech Stack:** Rust; matrix-sdk and matrix-sdk-ui 0.19.1 (`Room::is_call`, `SpaceRoom::room_type`, `Room::active_room_call_participants`, `Client::subscribe_to_room_updates`, `Room::get_member_no_sync`, `Room::get_member`); GPUI with gpui-component 0.11.0; wiremock through `MatrixMockServer`.

**Spec:** `docs/superpowers/specs/2026-12-22-voice-channels-display-design.md`. Wires: the "Voice channels" page of https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf. Component specs: `components/ListRow/README.md` and `components/PeopleGrid/README.md` in the loaf-design skill's `design-system/` copy (version 1797927510-dad2).

## Global Constraints

- Rust only; the workspace lints stand (no `unwrap`/`expect`/`panic` outside tests, no `as`, no float arithmetic, no `unsafe`).
- matrix-sdk and matrix-sdk-ui stay at 0.19.1, gpui-component at 0.11.0. No new dependency.
- No SDK type in core's public API.
- Code under `features/` draws only with `ui/` components and reads no theme token.
- Every string the app shows is in `crates/loaf-desktop/src/messages.rs`; tests name text through it.
- No test checks a constant against its own literal.
- The message pane (`features/shell/conversation.rs`, `ui/message*.rs`) and the timeline are left as they are. `shell.rs` changes only where it chooses the pane.
- Comments and commits say what the thing does. Commit trailer: `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.
- Tests: `mise exec -- ~/.local/share/mise/installs/cargo-cargo-nextest/0.9.152/bin/cargo-nextest nextest run -p <crate> --locked [-E 'test(<name>)']` (written `nextest …` below; core's integration tests need `--features test-support`). Lint: `mise run lint`.
- The spec is kept current in the same commit as any decision that differs from it.

## Review Focus

1. A room-update receiver that lags (`RecvError::Lagged`, more than 8 unread sync responses) reads as a change, and the list keeps following. Task 2.
2. A display name that is blank or only invisible characters shows the user id's local part. Task 3.
3. A voice room listed twice in one space (two categories) shows its people under both rows. Task 2.
4. A call membership with no readable expiry never fires the timer and never stops the list. Task 4.
5. Signing out while a room's members are loading ends the lists with no row published after. Task 3.

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/loaf-core/src/rooms.rs` | `ChannelKind`, `Participant`; `Channel.kind` |
| `crates/loaf-core/src/rooms/rows.rs` | `SpaceTree::channels_mut`, `forget_calls`, `participants` (one per person, named) |
| `crates/loaf-core/src/rooms/calls.rs` (new) | `ListedCalls`: fills people on a list's voice channels, says when they change, loads missing names |
| `crates/loaf-core/src/rooms/sdk.rs` | kind where a room becomes a `Channel`; the two followers use `ListedCalls` |
| `crates/loaf-core/src/rooms/service.rs` | keeps rows without people; says whether Home's rooms list is held |
| `crates/loaf-core/src/test_support.rs` | `SyncedRoom::voice`, `in_call`, `CallDevice`, `MembersAnswer`, `mount_members` |
| `crates/loaf-core/tests/integration/voice.rs` (new) | core's voice channel tests |
| `crates/loaf-desktop/src/ui/list_row.rs` | `Lead::Blank` |
| `crates/loaf-desktop/src/ui/row_list.rs` | `ListEntry::Nested` |
| `crates/loaf-desktop/src/ui/people_grid.rs` (new) | `PeopleGrid`, `GridPerson` |
| `crates/loaf-desktop/src/features/shell/channel_column.rs` | voice rows, people rows, `voice_channel` |
| `crates/loaf-desktop/src/features/shell/voice_pane.rs` (new) | `VoicePane` |
| `crates/loaf-desktop/src/features/shell.rs` | chooses the pane |
| `crates/loaf-desktop/src/messages.rs` | `NOBODY_IN_CALL`, `more_in_call` |
| `crates/loaf-desktop/tests/integration/voice.rs` (new) | the app's voice channel tests |
| `docs/mscs.md` | MSC3417, MSC4143 with MSC3401 |

---

### Task 1: A channel has a kind

**Files:**
- Modify: `crates/loaf-core/src/rooms.rs`, `crates/loaf-core/src/rooms/sdk.rs`, `crates/loaf-core/src/rooms/rows.rs` (test helpers), `crates/loaf-core/src/test_support.rs`, `crates/loaf-core/tests/integration/main.rs`, `docs/mscs.md`
- Modify (compile only, `kind: ChannelKind::Text` in each `Channel` literal): `crates/loaf-desktop/src/features/shell/channel_column.rs`, `crates/loaf-core/tests/integration/lists.rs`
- Test: `crates/loaf-core/tests/integration/voice.rs`

**Interfaces:**
- Produces, in `loaf_core::rooms`:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel { pub id: RoomId, pub name: String, pub joined: bool, #[serde(default)] pub kind: ChannelKind }

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ChannelKind {
    /// A room people write in.
    #[default]
    Text,
    /// A room people talk in (MSC3417), with the people in its call,
    /// who joined first first. Empty for a room the account isn't in.
    Voice { in_call: Vec<Participant> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant { pub user: UserId, pub name: String }
```

- Produces, in `test_support`: `SyncedRoom::voice(id: &str, name: &str) -> Self` (a room whose `m.room.create` has `"type": "org.matrix.msc3417.call"`, and whose hierarchy entry has `room_type` the same).
- `From<Option<&RoomType>> for ChannelKind` in `sdk.rs`: `RoomType::Call` is `Voice { in_call: vec![] }`, anything else `Text`. Used by `Channel::try_from(&SpaceRoom)` and by `home_room` (`room.room_type()`).

- [ ] **Step 1: Write the failing tests** in `voice.rs`, on a fixture of its own (as `messages`' tests have): space `!loaf:example.org` listing joined `!hangout:example.org` (voice), unjoined `!stage:example.org` (voice), joined `!general:example.org` (text); Home holding joined `!lounge:example.org` (voice, named "lounge") and a voice room direct with `@adalind:example.org`.

```rust
a_call_room_in_a_space_is_a_voice_channel      // rows == [voice("hangout", joined), voice("stage", !joined), text("general")], kinds Voice{in_call: []} / Text
a_call_room_on_home_is_a_voice_channel         // home_rooms == [Channel{ name:"lounge", kind: Voice{in_call: []}, .. }]
a_call_room_that_is_direct_is_a_conversation   // direct_messages has the Conversation for it; home_rooms doesn't hold it
a_voice_channel_is_voice_after_a_restart_offline // quit, sync and hierarchy refuse, relaunch: space rows equal the first
rows_kept_without_a_kind_read_as_text          // unit test in rooms.rs: serde_json::from_value::<Channel>(json!({"id":"!a:x","name":"a","joined":true})) has kind Text
```

- [ ] **Step 2: Run them; they fail to compile** (`ChannelKind` missing). `nextest -p loaf-core --features test-support -E 'test(voice::)'`
- [ ] **Step 3: Add the types, the `From` impl and `SyncedRoom::voice`; add `kind` to every `Channel` literal.**
- [ ] **Step 4: Run** `nextest -p loaf-core --features test-support` and `nextest -p loaf-desktop`. Expected: all pass.
- [ ] **Step 5: Add to `docs/mscs.md`:** `| MSC3417 (call rooms) | A room of type org.matrix.msc3417.call is a voice channel | Not required | Voice channels |`
- [ ] **Step 6: Commit** `feat(core): a channel says whether it is text or voice`

### Task 2: A voice channel in a space holds the people in its call

**Files:**
- Create: `crates/loaf-core/src/rooms/calls.rs`
- Modify: `rooms.rs` (`mod calls`), `rooms/rows.rs`, `rooms/sdk.rs` (`SpaceTreeWatcher`), `rooms/service.rs` (`follow_space`), `test_support.rs`, `docs/mscs.md`
- Test: `rooms/rows.rs` unit tests, `tests/integration/voice.rs`

**Interfaces:**
- Produces in `rows.rs`:
  - `SpaceTree::channels_mut(&mut self) -> Vec<&mut Channel>`: every channel in the tree, at any depth.
  - `forget_calls(rows: &[SpaceRow]) -> Vec<SpaceRow>`: the rows with every voice channel's `in_call` empty.
  - `participants(in_call: impl IntoIterator<Item = Person>) -> Vec<Participant>`: one per user, at their first place, named by `person_name` (their name, or their local part when it is `None` or doesn't show).
- Produces in `calls.rs`:

```rust
/// The calls of the voice channels one list shows.
pub(crate) struct ListedCalls { /* client, the watched rooms' update streams */ }
impl ListedCalls {
    pub(crate) fn new(client: Client) -> Self;
    /// Sets `in_call` on each joined voice channel of `channels` from the
    /// store, and watches those rooms from here on.
    pub(crate) async fn fill<'list>(&mut self, channels: impl IntoIterator<Item = &'list mut Channel>);
    /// Resolves when sync next touches a watched room. Never resolves
    /// with none watched.
    pub(crate) async fn changed(&mut self);
}
```

  `fill` reads `room.active_room_call_participants()` and names each from `room.get_member_no_sync` (Task 3 adds the load). It subscribes each watched room with `Client::subscribe_to_room_updates`, replacing the earlier subscriptions. `changed` treats `RecvError::Lagged` as a change and drops a closed receiver.
- `SpaceTreeWatcher` gains `calls: ListedCalls`; it fills the tree before each publish, and its `select!` gains an arm on `calls.changed()` that builds, fills and publishes again. `Spaces::load_tree` (the warm-up) fills nothing.
- `service.rs` `follow_space` keeps `forget_calls(&shown)` and shows `shown`.
- Produces in `test_support`: `CallDevice { user: &str, device: &str, joined_ms: u64, expires_ms: u64 }`; `SyncedRoom::in_call(self, devices: &[CallDevice]) -> Self` (one `org.matrix.msc3401.call.member` state event per device, state key `_{user}_{device}`, session content: `application: "m.call"`, `call_id: ""`, `scope: "m.room"`, `device_id`, `focus_active`/`foci_preferred` as the SDK's own tests write them, `created_ts: joined_ms`, `expires: expires_ms`); `SyncedRoom::left_call(self, user: &str, device: &str) -> Self` (the same state key with empty content). Check the content against `ruma-events` 0.36's `call::member` tests before writing it.

- [ ] **Step 1: Write the failing unit tests** in `rows.rs`:

```rust
a_person_on_two_devices_is_in_the_call_once     // participants([a, b, a]) == [a, b]
channels_mut_reaches_channels_inside_categories // a tree with a channel under a nested space: all ids returned
forgetting_calls_leaves_kinds_and_empties_people
```

- [ ] **Step 2: Write the failing integration tests** in `voice.rs` (member events of the people in the call are synced with the room through `with_members`, so names come from the store):

```rust
people_in_a_call_are_on_the_channel_oldest_first  // hangout in_call by joined_ms: [Adalind, Myra]
a_person_joining_a_call_arrives_as_an_update      // answer.set(.. in_call adds Juniper): wait_for_rows sees three; the diff is a Set, no Reset
a_person_leaving_a_call_leaves_the_channel        // left_call: back to two
a_channel_not_joined_holds_nobody                 // "stage" stays Voice{in_call: []}
a_room_in_two_categories_holds_its_people_twice   // Review Focus 3
kept_rows_hold_nobody                             // kept_space_rows(..) has hangout with in_call == []
a_list_that_fell_behind_still_follows             // Review Focus 1: 12 sync answers each changing another room, then one adding a person, with the list unread meanwhile; the person arrives
```

- [ ] **Step 3: Run; they fail.**
- [ ] **Step 4: Implement** `participants`, `channels_mut`, `forget_calls`, `ListedCalls`, the watcher arm, `follow_space`'s keep, the test support.
- [ ] **Step 5: Run** `nextest -p loaf-core --features test-support`. Expected: all pass.
- [ ] **Step 6: Add to `docs/mscs.md`:** `| MSC4143 (MatrixRTC), with MSC3401's call member event | Who is in a voice channel's call | Not required | Voice channels |`
- [ ] **Step 7: Commit** `feat(core): a voice channel in a space holds the people in its call`

### Task 3: Names come from the store, and a room's members load for one it lacks

**Files:**
- Modify: `rooms/calls.rs`, `rooms/sdk.rs` (`SpaceTreeWatcher`), `test_support.rs`
- Test: `tests/integration/voice.rs`

**Interfaces:**
- Produces on `ListedCalls`:

```rust
/// Loads the members of each watched room that has someone in its call
/// the store doesn't name; returns whether any loaded. A load that fails
/// is logged.
pub(crate) async fn load_missing_names(&mut self) -> bool;
```

  `fill` records the rooms where `get_member_no_sync` gave `None` for someone in the call. `load_missing_names` calls `room.get_member(user)` for one such person per room (the SDK then loads the room's members once and stores them).
- `SpaceTreeWatcher` after each publish: `if self.calls.load_missing_names().await { fill and publish again }`.
- A room-update for a watched room already republishes (Task 2), so a synced member event with a new name republishes.
- Produces in `test_support`: `MembersAnswer` with `set(&self, members: &[(&str, &str)])`, `refuse(&self)`, `answered(&self) -> usize`; `mount_members(server: &MatrixMockServer, room: &str, members: &[(&str, &str)]) -> MembersAnswer` (answers `GET /_matrix/client/v3/rooms/{room}/members`), in the shape of `HierarchyAnswer`.

- [ ] **Step 1: Write the failing tests:**

```rust
a_person_sync_named_asks_the_server_nothing        // members.answered() == 0 after the rows show "Adalind"
a_person_the_store_lacks_shows_their_local_part_then_their_name // HeldResponse on /members: rows show "myra"; release: rows show "Myra"
a_rooms_members_load_once                          // a second person the store lacks joins after the load: answered() == 1
members_that_wont_load_leave_the_local_part_and_are_asked_again // refuse(): "myra" stays; set(..) then another person joins: "Myra", answered() == 2
a_name_that_doesnt_show_is_the_local_part          // Review Focus 2: display name "\u{200B}" shows "myra"
a_person_changing_their_name_changes_the_row       // a synced member event renames Adalind: the row holds the new name
signing_out_while_members_load_ends_the_list       // Review Focus 5: held /members, sign out, release: wait_for_end, no batch after
```

- [ ] **Step 2: Run; they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `nextest -p loaf-core --features test-support`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(core): a person in a call is named from the store, or from the room's members once`

### Task 4: A membership that runs out leaves the call

**Files:**
- Modify: `rooms/calls.rs`
- Test: `tests/integration/voice.rs`, unit tests in `calls.rs`

**Interfaces:**
- `fill` also records the earliest time a room-call membership of a watched room runs out: for each watched room, `room.get_state_events_static::<CallMemberEventContent>()`, each original event's `content.memberships()` that `is_room_call()`, `expires_ts(Some(origin_server_ts))`, keeping those still ahead of now.
- `changed` also resolves when that time passes (`tokio::time::sleep_until`); with none recorded it waits on the rooms alone.
- Pure, in `calls.rs`: `fn earliest(times: impl IntoIterator<Item = Option<SystemTime>>, now: SystemTime) -> Option<Duration>`: the wait to the earliest time after `now`; `None` when there is none.

- [ ] **Step 1: Write the failing tests:**

```rust
// unit
the_wait_is_to_the_earliest_time_still_ahead   // earliest([now+5s, now+2s, now-1s, None], now) == Some(2s)
no_time_ahead_is_no_wait                        // earliest([None, now-1s], now) == None
// integration (real time, as the timeline tests run)
a_membership_that_runs_out_leaves_with_no_sync  // CallDevice{ joined_ms: now, expires_ms: 1500 }: rows hold the person, then within 5s hold nobody, with sync answering nothing new
a_membership_with_no_expiry_stays               // Review Focus 4: content without created_ts and origin_server_ts unreadable to the timer: the person stays and a later join still arrives
```

- [ ] **Step 2: Run; they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `nextest -p loaf-core --features test-support`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(core): a call membership that runs out leaves the voice channel`

### Task 5: Home's voice rooms hold their people, and load members only while Home's rooms are held

**Files:**
- Modify: `rooms/sdk.rs` (`follow_home`), `rooms/service.rs` (`home_rooms`, `follow_lists`)
- Test: `tests/integration/voice.rs`

**Interfaces:**
- `AccountSync::follow_home(&self, held: watch::Receiver<usize>, publish)`: after `home_rows`, fills the named rooms with a `ListedCalls`; `select!` gains arms on `calls.changed()` and `held.changed()`; `load_missing_names` runs only while `*held.borrow() > 0`.
- `RoomsService` holds a `watch::Sender<usize>`; `home_rooms()` returns its list `holding` a guard that adds one on creation and takes one off on drop.

- [ ] **Step 1: Write the failing tests:**

```rust
people_in_a_home_voice_rooms_call_are_on_the_channel
a_home_voice_room_asks_for_no_members_until_its_list_is_held // nothing holds home_rooms: after the call syncs and a 300ms wait, members.answered() == 0; then home_rooms() is taken: rows show the name, answered() == 1
dropping_homes_rooms_stops_the_member_loads                  // drop the list, a person the store lacks joins, 300ms: answered() unchanged
```

- [ ] **Step 2: Run; they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `nextest -p loaf-core --features test-support`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(core): a voice room on Home holds the people in its call`

### Task 6: The kit draws a nested person row and a people grid

**Files:**
- Modify: `crates/loaf-desktop/src/ui/list_row.rs`, `ui/row_list.rs`, `ui/pane_header.rs` (the new `Lead` arm), `ui.rs` (`mod people_grid`)
- Create: `crates/loaf-desktop/src/ui/people_grid.rs`
- Test: unit tests in `row_list.rs` and `people_grid.rs`

**Interfaces:**
- `Lead::Blank`: a 24px gap where an avatar would sit (the design system's `.lf-listrow-lead`). `PaneHeader` draws nothing for it.
- `ListEntry::Nested { key: SharedString, name: SharedString, lead: Lead }`: drawn as `ListRow::new(key, name).lead(lead).nested().state(RowState::Muted)`; never picked, skipped by the up and down keys, the height of a row.
- `people_grid.rs`:

```rust
pub struct GridPerson { pub id: SharedString, pub name: SharedString }

/// The people in a call, or the line that says nobody is in it.
#[derive(IntoElement)]
pub struct PeopleGrid { /* people, empty line */ }
impl PeopleGrid {
    /// `people` in order; `nobody` is what it says with none.
    pub fn new(people: Vec<GridPerson>, nobody: impl Into<SharedString>) -> Self;
}
```

  Per `components/PeopleGrid/README.md`: each person `Avatar::person(id, name).size(AvatarSize::Xl)` over the name in `TextStyle::TitleSm`, `SPACE_2` between, 88px wide, the name one line with an ellipsis; `SPACE_8` gaps and padding; wrapping, centred across and down; scrolling from the top when taller than the pane (an `id`'d `overflow_y_scroll` div around a `min_h_full` centred wrapper). With no people: `Text::new(TextStyle::Body, nobody).tone(Tone::Muted)` centred. Debug labels: `person {name}` on each person, `text {words}` on the empty line (as `Text` has).
- Use `IconName::Volume2` nowhere here; Task 7 does.

- [ ] **Step 1: Write the failing tests:**

```rust
// row_list.rs
a_nested_entry_cant_be_selected          // clicking it leaves selection None
the_keys_step_past_nested_entries        // channel, nested, nested, channel: down from the first selects the fourth
a_nested_entry_is_indented_under_its_row // its name's left edge is right of a plain row's name's left edge
// people_grid.rs
everyone_is_drawn_in_order               // 12 people: bounds found for each "person …"; the second is right of the first on the same line
people_wrap_to_a_new_line                // in a 400px pane, some person sits below the first
a_grid_taller_than_the_pane_starts_at_its_top // 40 people in a 300px tall pane: the first person's top is at the pane's top padding
nobody_says_so                           // PeopleGrid::new(vec![], "x y"): "text x y" is shown and no "person" is
```

- [ ] **Step 2: Run; they fail.** `nextest -p loaf-desktop -E 'test(ui::)'`
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the same. Expected: all pass.**
- [ ] **Step 5: Commit** `feat(desktop): the kit draws a nested person row and a people grid`

### Task 7: The column lists voice channels with their people, and picking one shows the voice pane

**Files:**
- Modify: `features/shell/channel_column.rs`, `features/shell.rs`, `messages.rs`, `tests/integration/main.rs`, `tests/integration/support.rs` (selectors `person`, `pane_header` if absent)
- Create: `features/shell/voice_pane.rs`, `tests/integration/voice.rs`
- Test: unit tests in `channel_column.rs`, `tests/integration/voice.rs`

**Interfaces:**
- `messages.rs`: `pub const NOBODY_IN_CALL: &str = "Nobody is in this call.";` and `pub fn more_in_call(count: usize) -> String` giving `"{count} more"`.
- `channel_column.rs`:
  - `const PEOPLE_SHOWN: usize = 8;`
  - `channel_row` leads with `IconName::Volume2` for `ChannelKind::Voice`, `IconName::Hash` for `Text`.
  - `fn channel_entries(channel: &Channel, category: Option<&str>) -> Vec<ListEntry>`: the row, then for a voice channel its first eight people as `ListEntry::Nested` led by `Lead::Avatar(Avatar::person(user, name))`, keyed `{row key} {user id}`, then, with more than eight, one `Nested` led by `Lead::Blank` named `more_in_call(rest)`, keyed `{row key} more`. `space_entries` and `home_entries` use it.
  - `pub fn space_voice_channel(rows: &[SpaceRow], key: &str) -> Option<Channel>` and `pub fn home_voice_channel(rooms: &[Channel], key: &str) -> Option<Channel>`: the joined voice channel the row keyed `key` is for.
- `voice_pane.rs`: `#[derive(IntoElement)] pub struct VoicePane` with `VoicePane::new(channel: &Channel)`; draws `PaneHeader::new(name).lead(Lead::Icon(IconName::Volume2))` over `PeopleGrid::new(people, messages::NOBODY_IN_CALL)`.
- `shell.rs`: `conversation: Option<(SharedString, Entity<Conversation>)>` becomes `open: Option<(SharedString, OpenRoom)>` with `enum OpenRoom { Messages(Entity<Conversation>), Voice }`. `open_selected_room` opens `Voice` when `ColumnContent::voice_channel(&key, cx)` is `Some`, and asks core for no timeline then. The render draws `VoicePane::new(&channel)` from the channel as the list holds it now. A selected voice row whose channel is no longer a joined voice channel closes the pane (the row list already drops a selection that can't be picked).

- [ ] **Step 1: Write the failing unit tests** in `channel_column.rs`:

```rust
a_voice_channels_people_follow_its_row          // shown(entries) == ["hangout", "Adalind", "Myra", "general"]
eight_people_show_eight                          // 8 people: 8 nested entries, none named more_in_call(..)
twelve_people_show_eight_and_the_rest_counted    // last nested entry's name == messages::more_in_call(4)
an_unjoined_voice_channel_lists_nobody           // only its row, access Unjoined
a_persons_row_opens_no_room                      // space_room(rows, "{key} @adalind:x") == None
the_voice_channel_of_a_row_is_found_by_its_key   // space_voice_channel(..) is Some for the voice row, None for a text row and for an unjoined voice row
a_room_under_two_categories_keys_its_people_apart // all entry keys are distinct
```

- [ ] **Step 2: Write the failing integration tests** in `tests/integration/voice.rs` (fixture: space Loaf with joined voice "hangout" holding Adalind and Myra, joined text "general" with one message, unjoined voice "stage"; Home with voice "lounge" holding nobody):

```rust
a_voice_channel_lists_the_people_in_its_call     // list_row("hangout"), then list_row("Adalind"), list_row("Myra") below it, each further right than "hangout"
picking_a_voice_channel_shows_the_people_in_the_pane // click hangout: "pane-header hangout", person("Adalind"), person("Myra"); no text(NO_MESSAGES_YET)
a_voice_channel_with_nobody_says_so              // on Home, click lounge: text(messages::NOBODY_IN_CALL)
picking_a_text_channel_still_shows_its_messages  // click general: its message's text is shown, no person(..)
a_person_joining_shows_in_the_column_and_the_pane // answer.set adds Juniper while hangout is open: list_row("Juniper") and person("Juniper")
a_persons_row_cant_be_picked                     // click list_row("Adalind"): the pane still reads "Pick a channel."
an_unjoined_voice_channel_cant_be_picked         // click list_row("stage"): the pane still reads "Pick a channel."
leaving_the_open_voice_channel_closes_the_pane   // sync marks hangout left, hierarchy lists it unjoined: text(messages::PICK_A_CHANNEL) returns
twelve_people_are_all_in_the_pane                // 12 in the call: 8 rows and list_row(&messages::more_in_call(4)) in the column, 12 person(..) in the pane
```

- [ ] **Step 3: Run; they fail.** `nextest -p loaf-desktop`
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run** `nextest -p loaf-desktop`. Expected: all pass.
- [ ] **Step 6: Commit** `feat(desktop): voice channels show the people in their calls`

### Task 8: The gate, and the running app

- [ ] **Step 1:** `mise run lint`. Expected: clean.
- [ ] **Step 2:** `nextest run --workspace --locked`. Expected: every test passes.
- [ ] **Step 3:** Read the spec against the code; bring the spec up to date where they differ, in one commit.
- [ ] **Step 4:** `pgrep -fl -i loaf`: with no Loaf Chat running, start the debug build (`mise tasks` names the run task), open a space with a voice channel on the mochi account (Chris signs in if no session is kept), and screenshot the column and the voice pane in both appearances. A call needs someone in it: ask Chris to join one from another client for the screenshot.
- [ ] **Step 5:** Compare the screenshots with the VoiceColumn, VoicePane and VoicePaneEmpty boards; fix what differs and rerun Steps 1 and 2.
- [ ] **Step 6:** Move the card: it is In progress from Task 1's first edit.
