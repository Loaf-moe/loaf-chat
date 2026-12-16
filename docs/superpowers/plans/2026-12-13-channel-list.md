# Sync and the Channel List Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `loaf-core` syncs and reports the account's spaces and channels as live lists, and the desktop app shows a first-sync page and then the rail, channel column and profile card.

**Architecture:** A new `rooms` module in `loaf-core` runs matrix-sdk-ui's `SyncService`, `RoomListService` and `SpaceService` for the signed-in client and maps what they report into the core's own row types; the only rules of our own are the ones the SDK has no answer for (see "What the dependencies already do"). The desktop bridge turns each observable and list into a GPUI entity; `app.rs` routes on them; two feature folders lay out `ui/` components, with the channel column on gpui-component's `v_virtual_list`.

**Tech Stack:** Rust, matrix-sdk and matrix-sdk-ui `=0.19.1`, eyeball and eyeball-im, tokio, GPUI with gpui-component `=0.11.0`, wiremock through `MatrixMockServer`.

**Spec:** `docs/superpowers/specs/2026-12-11-channel-list-design.md`. Wires: the "Channel list" and "First sync" pages of [Loaf Chat wires](https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf). Read both, and `docs/rust-style.md`, `docs/documentation.md` and `docs/agent-lessons.md`, before the first task.

## Global Constraints

- Rust only. Workspace lints as they stand (no `unsafe`, no float arithmetic, no `as` casts, no unwrap/expect/panic outside tests). `mise run check` green before each PR; run single tests while working.
- matrix-sdk stays at `=0.19.1`; `matrix-sdk-ui` joins at `=0.19.1`; `eyeball-im` and `eyeball-im-util` at the versions it resolves.
- Dependencies first. Before writing anything, check "What the dependencies already do" and the dependency's source. Code of our own exists only for a gap named there; a new gap found while building is added to that table with its reason, in the same commit.
- No SDK type crosses the core's boundary. `eyeball_im::VectorDiff` is not an SDK type and may.
- Feature code (`features/`, `app.rs`) draws with `ui/` components only: it reads no token and sets no font, size, colour or radius. Holding state a Loaf component runs on is fine. `ui/` components build on gpui-component where it makes sense: read its source under `~/.cargo/registry/src/*/gpui-component-0.11.0/src/` (`progress`, `list`, `sidebar`, `avatar`, `icon.rs`) before writing one.
- The wires are the scope. Nothing they don't show is built: no unread badges, no joining, no folding, no row animation, no sign-out inside the shell.
- Copy is exact, from the spec: "Your loaf is" + emphasised "rising"; "130 of 310 rooms" as `"{arrived} of {expected} rooms"`; "connecting to {server}"; "can't reach {server}" with "Trying again."; "can't sync with {server}" with "{server} doesn't support Simplified Sliding Sync (MSC4186)."; "sign out"; "home"; "Direct messages"; "Rooms"; "direct message"; "Pick a channel."; "Pick a conversation.". No emoji in Loaf's own copy.
- Functions are named for what they do, verb first. Conversions are `From`/`TryFrom`. Types construct themselves.
- Tests: unit tests in `#[cfg(test)] mod unit_tests` at the bottom of the module; integration tests in `tests/integration/<flow>.rs`, public API only. A test asserts on output.
- Two PRs: Part 1 (core) on `feat/channel-list-core` into `rust`; Part 2 (desktop) on `feat/channel-list` stacked on it. Commits end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`. Never merge.
- Basecamp card 10598382253 moves to "In progress" before the first edit and "Code Review" when PR 1 opens.

## Review Focus

Each line's test is in the task named.

1. **A space that contains itself** (A lists B, B lists A): rows end and each room shows once per path. Task 2.
2. **An account with no rooms, or a server that sends no count**: `Gathering` still reaches `Ready` instead of waiting forever. Task 4.
3. **Signing out while the first sync runs**: sync stops, every list ends, the store wipes, nothing panics. Task 4.
4. **The hierarchy call fails** (403 or 404 for a space the server won't describe, or the server is down): the space keeps showing the rows it last had. Task 5.
5. **Names that are empty, whitespace, emoji only, or very long**: the row shows something, sorts stably, and ends in an ellipsis in the column. Tasks 2 and 8.

---

## What the dependencies already do

Read before any task. Source is under `~/.cargo/registry/src/*/`. Our code is the last column and nothing more.

| Need | Already there | What we add |
|---|---|---|
| Sync that starts, stops, survives drops | matrix-sdk-ui `SyncService` with `with_offline_mode()`: `State::{Idle, Running, Terminated, Error, Offline}`, probes `/versions` and resumes by itself | Map its state to ours; restart after `Error` |
| First-sync progress | `RoomListService::all_rooms().loading_state()`: `Loaded { maximum_number_of_rooms }`; the list's entries | Compare the two; remember that a sync finished |
| Is sliding sync supported | `Client::supported_versions()` and `FeatureFlag::Msc4186` | One check before the first start |
| The rail's spaces | `spaces::SpaceService::subscribe_to_top_level_joined_spaces()`: the rows now and batched `VectorDiff`s, already limited to top-level joined spaces, in the user's own space order (MSC3230), cycles removed by its `SpaceGraph` | Map `SpaceRoom` to `Space` |
| A space's children, joined or not | `SpaceService::space_room_list(id)` → `SpaceRoomList`: the hierarchy call, pagination, `SpaceRoom { room_id, display_name, room_type, state, children_count, .. }`, rows in Matrix's order (`order`, then when added, then id), updated as rooms are joined and left | One list per category, made into a space's rows; the last rows kept for an offline start |
| Which joined rooms are inside a space | `SpaceService::space_filters()` and `subscribe_to_space_filters()`: each space's descendants | Their union decides what is on Home. Found while building: the service updates its filters a moment after a sync, so a room joined in the same sync as a space that lists it would pass Home's filter first; when a batch of Home's entries brings a room the list didn't hold (a room a message moves comes as a remove and an insert of one it holds, and doesn't count), `space_filters()` (which rebuilds from the client's rooms at once) sets the filter first and that batch isn't published |
| Home's rooms and DMs | `RoomListService::all_rooms().entries_with_dynamic_adapters()`: live `VectorDiff`s, a settable filter (`filters::new_filter_joined`, `new_filter_category(People \| Group)`, `new_filter_all`, `new_filter_not`, or any closure), sorted most recent first | The Home filter; grouping a person's several rooms; Rooms sorted by name on each change, then reconciled |
| A space's list gaining and losing children | Nothing: `SpaceRoomList` only updates rows it already holds (`spaces/room_list.rs:128-170`) | Found while building: the core reads each joined space's synced `m.space.child` state and loads the space again when it differs |
| Home's filter seeing a room's real type | The room list caches a room's fields when it is first created, before its info is applied (matrix-sdk-base `store/mod.rs:370`) | Found while building: Home's filter reads the room's live state |
| Stopping sync | `SyncService::stop` can lose its stop message when sent before the room list's loop listens (`sync_service.rs:286`) and then waits forever | Found while building: the stop is sent again every 100 ms until `stop` returns. The encryption sync's stop can't be sent again, so a stop waits at most 5 s, then logs and lets the store close. Past that bound the SDK's supervisor carries on stopping and the service still reads `Running`, so a start in that window does nothing; its later `Idle` is treated as a halt, and the sync is started again if the session still wants it |
| Diffs to the apps | eyeball-im `VectorDiff`, `ObservableVector` | `reconcile`: the SDK's space list clears and refills on every change and its room list resets on a new filter, neither of which a row animation can use; rows that share a key leave from the end as removes, never a `Truncate`. A reader more than 16 batches behind gets eyeball-im's `Reset` (`vector/subscriber.rs`), which `LiveList::next` turns back into inserts, removes and sets against the rows it holds |
| Storing small values with the account | The state store's custom values (`set_custom_value`), wiped with the store | Three keys |
| A scrolling, virtualised list | gpui-component `v_virtual_list` with `VirtualListScrollHandle`, its `Scrollbar`, and its `SelectUp`/`SelectDown` key bindings | Our `ListRow` and `ListSection` as what it draws; picking a row by key, skipping headers and rows that can't be picked |
| Sections, selection and keys in one widget | gpui-component `List` and `ListDelegate` (`list/`) | Not used, found while building: it measures one header height from section 0 and gives every section that has rows that slot (so with the headerless first section measured, every header is 0 tall) (`list/list.rs:541-561`, `list/cache.rs:203-214`), where a space's own channels have no header and the first header sits closer to the top; and every row is clickable and selectable with no way to leave one out (`list.rs:585-617`), where labels and unjoined channels can't be picked |
| A list row | gpui-component `ListItem` (`list/list_item.rs`): the hover fill from `tokens.list_hover` (:229-233), the selected fill `accent` when `list.active_highlight` is off (:260-265), no hover or press while `disabled` (:193), padding, height, radius and shadow through `refine_style` (:211) | `ListRow` lays it out to the design system's page, with the inset focus ring as a `shadow`. `Theme::wear_list_fills` sets `list_hover` to `surface-sunken` and `accent` to `neutral-soft` in the scheme's exact colours, and turns the active highlight off: its own fill, `list_active`, is capped at 20% opacity (`theme/schema.rs:1057-1062`) |
| A hairline | gpui-component `Separator` (`separator.rs`) | Not used: its line is an absolutely placed 1px child (`separator.rs:79-83`) of a base with no size across the line (`:30`, `:42`), so it takes no space and overlaps its neighbours unless put in a sized box; and it isn't an `InteractiveElement`, so it can't carry the debug label the tests find it by. That sized box alone draws the line: `Divider` is it |
| A sidebar | gpui-component `Sidebar`, `SidebarGroup`, `SidebarMenuItem` (`sidebar/`): header, footer, groups, items with icon, active, suffix, nested children | Not used: it draws its own rows, and the design system fixes ours. `List` gives the same mechanics with our rows |
| A progress bar | gpui-component `Progress` (`progress/progress.rs`): `value`, `color` | Wrap it with the design system's height and colours |
| Tooltips, icons, scrollbars | gpui-component `Tooltip`, `Icon`/`IconName`, `scroll` | Nothing |
| A rail of spaces | Nothing in gpui-component | `SpaceRail`, from the kit's `IconButton` and `Avatar` |

Two things the app shows are therefore the SDK's order, as other Matrix clients show them: the rail follows the user's own space order, and a space's channels follow the admin's `order` and then the order they were added.

# Part 1: Core (PR 1)

File map, all under `crates/loaf-core/`:

| File | Holds |
|---|---|
| `src/rooms.rs` | `Rooms` handle, `RoomId`, the public row types, module docs |
| `src/rooms/rows.rs` | The rules of our own, pure: a space's rows, grouping direct rooms, name fallbacks |
| `src/rooms/live_list.rs` | `LiveList<T>`; `reconcile` |
| `src/rooms/sync.rs` | `SyncState` and how it is derived |
| `src/rooms/profile.rs` | `Profile`, `Profiles` |
| `src/rooms/sdk.rs` | The only file naming matrix-sdk types: the three services, the mappings, the custom values |
| `src/rooms/service.rs` | `RoomsService`: owns the SDK services and the list tasks; started and stopped by `Session` |
| `src/session/lifecycle.rs`, `state.rs` | Start and stop hooks, `Account::rooms()`, `Account::profile()` |
| `src/test_support.rs` | `SyncedRoom`, `mount_sliding_sync`, `mount_hierarchy` for both crates' tests |
| `tests/integration/sync.rs`, `lists.rs`, `profile.rs` | The flows |

### Task 1: Public types and `LiveList`

**Files:**
- Create: `crates/loaf-core/src/rooms.rs`, `crates/loaf-core/src/rooms/live_list.rs`
- Modify: `crates/loaf-core/src/lib.rs` (add `pub mod rooms;`), `crates/loaf-core/Cargo.toml` (add `matrix-sdk-ui = { version = "=0.19.1", default-features = false, features = ["rustls-aws-lc-rs"] }`, and `eyeball-im`, `eyeball-im-util` and `futures-util` at the versions matrix-sdk-ui 0.19.1 already resolves in `Cargo.lock`)

**Interfaces:**
- Produces, in `rooms.rs`:

```rust
/// A room's id, checked: `TryFrom<&str>` with `type Error = InvalidRoomId`.
pub struct RoomId(String);            // as_str(); Clone, Debug, PartialEq, Eq, Hash, Ord
pub struct Space { pub id: RoomId, pub name: String }
pub struct Channel { pub id: RoomId, pub name: String, pub joined: bool }
pub enum SpaceRow {
    /// `path` is the category's name after its parents': ["Projects", "Archive"].
    Category { id: RoomId, path: Vec<String>, joined: bool },
    Channel(Channel),
}
pub enum DirectRow {
    /// A person's only direct room, or a group chat.
    Conversation { room: RoomId, name: String, kind: ConversationKind },
    /// The label over a person's several direct rooms.
    Person { user: UserId, name: String },
    /// One of those rooms; `name` is `None` when the room has none.
    Nested { room: RoomId, name: Option<String> },
}
pub enum ConversationKind { Person, Group }
```

  All derive `Debug, Clone, PartialEq, Eq`. `ConversationKind` is there because the wires draw a person round and a group rounded-square.
- Produces, in `live_list.rs`:

```rust
pub struct LiveList<T> { /* rows now + a stream of batched diffs */ }
impl<T: Clone + Send + Sync + 'static> LiveList<T> {
    pub fn rows(&self) -> &[T];
    /// Waits for the next batch, applies it to `rows`, and returns it. `None` once the list has ended.
    pub async fn next(&mut self) -> Option<Vec<eyeball_im::VectorDiff<T>>>;
    /// From rows and a stream of batches, as the SDK's lists hand them out.
    pub(crate) fn new(rows: Vec<T>, diffs: impl Stream<Item = Vec<VectorDiff<T>>> + Send + 'static) -> Self;
    pub(crate) fn ended() -> Self;      // empty; `next` is `None` at once
}
pub(crate) trait Keyed { type Key: Eq + Hash + Clone; fn key(&self) -> Self::Key; }
/// Changes `list` into `rows` with inserts, removes and sets that leave kept rows in place.
/// Every list goes through this, so the apps only ever see inserts, removes and sets.
pub(crate) fn reconcile<T: Keyed + Clone + PartialEq>(list: &mut eyeball_im::ObservableVector<T>, rows: Vec<T>);
```

- [ ] **Step 1: Write the failing tests** in `live_list.rs`:

```rust
#[test] fn a_new_row_arrives_as_one_insert()      // [a,c] -> [a,b,c] yields exactly [Insert { index: 1, value: b }]
#[test] fn a_gone_row_leaves_as_one_remove()
#[test] fn a_changed_row_is_set_in_place()
#[test] fn a_moved_row_is_removed_then_inserted() // the list ends equal to the target
#[test] fn equal_rows_yield_no_diff()
#[tokio::test] async fn next_applies_the_batch_to_rows()
#[tokio::test] async fn an_ended_list_is_empty_and_done()
#[test] fn a_room_id_needs_its_sigil_and_server() // "!a:x" ok; "a:x", "!a", "" are InvalidRoomId
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-core --lib rooms` — expected: fails to compile.
- [ ] **Step 3: Implement.** `reconcile`: remove every row whose key is absent from `rows`; then for each target index leave an equal row, `set` one with the same key, pull a later one with that key forward, or `insert` a new one.
- [ ] **Step 4: Run** — expected: pass.
- [ ] **Step 5: Commit** `feat(core): the channel list's row types and live lists`.

### Task 2: The rules of our own, pure

**Files:**
- Create: `crates/loaf-core/src/rooms/rows.rs`

**Interfaces:**
- Consumes: Task 1's types.
- Produces:

```rust
/// One thing a space lists: a room, or a space with what it lists in turn (`Some` once its own list has loaded).
pub(crate) enum Child { Channel(Channel), Space { space: Space, joined: bool, tree: Option<SpaceTree> } }
/// What a space lists, as far down as they go.
pub(crate) struct SpaceTree { pub children: Vec<Child> }
impl SpaceTree { pub(crate) fn rows(&self) -> Vec<SpaceRow>; }

/// One direct or group room from the SDK's room list, most recent first; `new` decides which from its direct targets.
pub(crate) enum DirectRoom { Person(PersonRoom), Group(GroupRoom) }
impl DirectRoom { pub(crate) fn new(id: RoomId, name: Option<String>, people: Vec<Person>, direct_targets: &[UserId]) -> Self; }
pub(crate) struct PersonRoom { pub id: RoomId, pub name: Option<String>, pub person: Person }
pub(crate) struct GroupRoom { pub id: RoomId, pub people: Vec<Person> }
pub(crate) struct Person { pub user: UserId, pub name: Option<String> }
pub(crate) fn group_by_person(rooms: &[DirectRoom]) -> Vec<DirectRow>;
```

Rules (spec, "A space's rows" and "Home's rows"). Order is never ours: both functions keep the order they are given.
- **`SpaceTree::rows`**: the channels first, then each space as `Category` followed by its channels, depth first, a parent before its children; `path` is the names from the first category down. It only lays out what the tree holds. The tree is built in `sdk.rs`, which reads each `SpaceRoom` once. `tree_of` coordinates: `is_invite` leaves out what the account is only invited to, `is_space_on` leaves out a space already on the path above, so a space that contains itself ends, `child_of` picks a channel or a space, and `space_child_of` converts a space and attaches its tree (`subtree_of`) once its list has loaded. `TryFrom<&SpaceRoom>` for `Channel` and `Space` gives a blank name the room's id; `Channel`'s sets `joined` from the SDK's state, and a space's `joined` comes from `is_joined` in `space_child_of`. Home's rooms are read in `sdk.rs` too, which hands each direct room's values to `DirectRoom::new`: a room direct with exactly one person is `DirectRoom::Person`, any other `DirectRoom::Group`, so `group_by_person` matches on the variant.
- **`group_by_person`**: a room direct with one user, where that user has no other such room, is `Conversation { kind: Person }` named for the person. A user with several is `Person` at the place of their most recent room, then a `Nested` per room. A room direct with several users, or with none, is `Conversation { kind: Group }` named with its people joined by ", ".
- **Names**: a name made only of whitespace and characters drawn as nothing (Unicode Default_Ignorable_Code_Point: U+200B and the like) counts as no name. One rule in `rows.rs` names spaces, space rows and Home alike, from the room's own `m.room.name`, never the SDK's computed display name (whose English "Empty Room" Loaf never shows): a room or space with no name is its room id, a person with no name is their user id's local part, and a group with no people is its room id.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn channels_come_before_categories()
#[test] fn a_nested_category_carries_its_path()
#[test] fn the_given_order_is_kept()
#[test] fn an_unjoined_channel_stays_in_place()
#[test] fn an_unjoined_category_keeps_its_channels()
#[test] fn a_room_in_two_categories_shows_in_both()
#[test] fn one_direct_room_is_one_row()
#[test] fn several_direct_rooms_nest_under_the_person()    // Person, Nested { name: Some }, Nested { name: None }
#[test] fn a_room_with_several_people_is_a_group_chat()    // "Adalind, Myra", kind Group
#[test] fn a_room_direct_with_exactly_one_person_is_theirs() // DirectRoom::new with 0, 1 and 2 targets
#[test] fn blank_and_emoji_names_still_show()              // Review Focus 5

// in sdk.rs, where the tree is built from the SDK's lists:
#[test] fn invites_are_left_out_of_a_spaces_tree()
#[test] fn a_space_inside_itself_ends()                    // Review Focus 1
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-core --lib rooms::rows` — expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — expected: pass.
- [ ] **Step 5: Commit** `feat(core): a space's rows and direct rooms grouped by person`.

### Task 3: `SyncState` and how it is derived

**Files:**
- Create: `crates/loaf-core/src/rooms/sync.rs`

**Interfaces:**
- Produces:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncState {
    Gathering { progress: Option<Progress>, reachable: Reachability },
    Ready { reachable: Reachability },
    Unsupported { server: String, feature: RequiredFeature },
}
pub struct Progress { pub arrived: u32, pub expected: u32 }
pub enum Reachability { Reachable, CantReach { server: String } }
pub enum RequiredFeature { SimplifiedSlidingSync }
impl RequiredFeature { pub const fn msc(self) -> u16 }      // 4186
pub struct SyncStates { /* eyeball Subscriber */ }
impl SyncStates { pub fn get(&self) -> SyncState; pub async fn next(&mut self) -> Option<SyncState>; }

/// What the adapter reports; `SyncState::after` is the whole rule.
pub(crate) struct SyncReport {
    pub finished_before: bool,          // a sync finished on this device earlier
    pub expected: Option<u32>,          // the server's count for the all-rooms list
    pub arrived: u32,                   // entries that list holds
    pub running: bool,                  // false while offline, errored or restarting
}
impl SyncState {
    pub(crate) fn after(report: &SyncReport, server: &str) -> Self;
    /// Whether this state is the first time the sync counts as finished.
    pub(crate) fn finishes_first_sync(&self, report: &SyncReport) -> bool;
}
```

`SyncStates` has the shape of `SessionStates`: the first `next()` yields the current state at once. `after`: `Ready` when `finished_before`, or when `expected` is `Some(n)` and `arrived >= n`; otherwise `Gathering` with `progress` `Some` once `expected` is known. `reachable` is `CantReach { server }` whenever `running` is false.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn before_the_count_progress_is_none()
#[test] fn with_the_count_progress_is_arrived_of_expected()   // 130 of 310
#[test] fn all_rooms_arrived_is_ready()
#[test] fn more_than_expected_is_ready()                      // the count moved mid-sync
#[test] fn an_account_with_no_rooms_is_ready()                // Review Focus 2: expected Some(0)
#[test] fn finished_before_is_ready_at_once()                 // whatever the counts say
#[test] fn not_running_is_cant_reach_in_either_state()        // names the server
#[test] fn the_msc_is_4186()
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-core --lib rooms::sync` — expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — expected: pass.
- [ ] **Step 5: Commit** `feat(core): the sync state the apps show`.

### Task 4: Sync runs with the session

**Files:**
- Create: `crates/loaf-core/src/rooms/service.rs`, `crates/loaf-core/src/rooms/sdk.rs`, `crates/loaf-core/tests/integration/sync.rs`
- Modify: `crates/loaf-core/src/session/lifecycle.rs` (`SignedInClient` gains `rooms: Arc<RoomsService>`; `set_signed_in`, `set_app_state`, `sign_out`, `sign_out_locally`), `crates/loaf-core/src/session/state.rs` (`Account::rooms`), `crates/loaf-core/src/rooms.rs` (`Rooms`), `crates/loaf-core/src/test_support.rs`, `crates/loaf-core/tests/integration/main.rs` and `support.rs`

**Interfaces:**
- Consumes: Task 3.
- Produces:

```rust
impl Account { pub fn rooms(&self) -> Rooms; }
#[derive(Clone)] pub struct Rooms { /* session + which sign-in */ }
impl Rooms { pub fn sync(&self) -> SyncStates; }

// service.rs
pub(crate) struct RoomsService { /* SyncService, state: SharedObservable<SyncState>, tasks */ }
impl RoomsService {
    pub(crate) async fn new(client: &MatrixClient, runtime: &Arc<CoreRuntime>) -> Arc<Self>;
    /// Starts syncing; does nothing when already running or when the server is unsupported.
    pub(crate) async fn start(&self);
    /// Stops syncing and waits until it has stopped, so the store can close.
    pub(crate) async fn stop(&self);
    pub(crate) fn states(&self) -> SyncStates;
}

// test_support.rs (feature `test-support`)
pub struct SyncedRoom { /* id, name, is_space, children with order, direct_with, heroes */ }
impl SyncedRoom { pub fn room(id: &str, name: &str) -> Self; pub fn space(id: &str, name: &str) -> Self; /* builder setters */ }
/// Mounts `/versions` with MSC4186 on and a sliding sync answer holding `rooms`, counting `total` rooms.
pub async fn mount_sliding_sync(server: &MatrixMockServer, rooms: &[SyncedRoom], total: u32);
```

- `Rooms::sync` on a handle whose sign-in has ended yields a subscriber that ends (`next` is `None`).
- **Order in the session:** `set_signed_in` builds the service and, in the foreground, starts it before publishing `SignedIn`. `set_app_state(Background)` stops it before `close_stores`; `Foreground` reopens the stores and then starts it. Both sign-outs stop it before `close_stores`.
- **Adapter (`sdk.rs`):** build with `SyncService::builder(client).with_offline_mode().build()`. Before the first start, read `client.supported_versions()`: an answer without `FeatureFlag::Msc4186` publishes `Unsupported { server, feature: SimplifiedSlidingSync }` and nothing starts; no answer is `CantReach`, retried with backoff. `running` is `State::Running`; `State::Offline` is not running; `State::Error` or an unasked `Terminated` is not running, logged with its cause, and restarted with the same doubling backoff as `watch_token_changes` (1s up to 60s). `expected` comes from `RoomListService::all_rooms().loading_state()` (`Loaded { maximum_number_of_rooms }`; a `Loaded` with `None` counts as the number arrived, so the page can't wait forever); `arrived` from that list's entries.
- **"A sync has finished"** is a store custom value, key `loaf.first_sync_finished`, written when `finishes_first_sync` is true and read at `new`. Sign-out wipes the store, so it goes with it. A store that won't say reads as not finished (the first-sync page shows once more). A restore whose sync can't be set up on the store (busy, locked by the other copy of the app, full) stays signed out and wipes nothing, as a failing secret store does: the store holds the account's E2EE keys.
- `server` in every state is the signed-in user id's server name.

- [ ] **Step 1: Write the failing integration tests** in `sync.rs` (sign in with `launch_signed_in`, then mount):

```rust
#[tokio::test] async fn the_first_sync_counts_up_to_ready()       // total 3, rooms arrive: Gathering{None} -> Gathering{Some(1 of 3)}.. -> Ready{Reachable}
#[tokio::test] async fn a_later_start_is_ready_at_once()          // quit, launch again with the server down: first state is Ready
#[tokio::test] async fn a_server_that_stops_answering_is_cant_reach_and_back() // sync 500s -> CantReach{server: host}; answers again -> Reachable
#[tokio::test] async fn a_server_without_sliding_sync_is_unsupported() // /versions without the flag -> Unsupported{server, SimplifiedSlidingSync}, no sync request made
#[tokio::test] async fn an_account_with_no_rooms_reaches_ready()  // Review Focus 2
#[tokio::test] async fn signing_out_mid_sync_ends_it()            // Review Focus 3: hold the sync answer, sign_out(); SyncStates::next() is None, device.is_wiped()
#[tokio::test] async fn the_background_stops_sync_before_the_store_closes() // set_app_state(Background): !device.has_open_store(); Foreground: sync requests resume
#[tokio::test] async fn a_handle_from_an_ended_sign_in_says_so()  // old Account::rooms().sync().next() is None
```

  Use `wait_until` from `support.rs`; no sleeps (see `docs/superpowers/plans/2026-12-05-tests-wait-for-events.md`).
- [ ] **Step 2: Run** `cargo nextest run -p loaf-core --test integration sync` — expected: fail to compile.
- [ ] **Step 3: Implement** `mount_sliding_sync`, the adapter, `RoomsService` and the session hooks.
- [ ] **Step 4: Run** the same command, then `cargo nextest run -p loaf-core` — expected: all pass, sign-in tests included.
- [ ] **Step 5: Commit** `feat(core): sync starts with the session and reports its state`.

### Task 5: The four lists

**Files:**
- Modify: `crates/loaf-core/src/rooms/service.rs`, `crates/loaf-core/src/rooms/sdk.rs`, `crates/loaf-core/src/rooms.rs`, `crates/loaf-core/src/test_support.rs`
- Create: `crates/loaf-core/tests/integration/lists.rs`

**Interfaces:**
- Consumes: Tasks 1, 2 and 4.
- Produces:

```rust
impl Rooms {
    pub fn spaces(&self) -> LiveList<Space>;
    pub fn space(&self, id: &RoomId) -> LiveList<SpaceRow>;
    pub fn direct_messages(&self) -> LiveList<DirectRow>;
    pub fn home_rooms(&self) -> LiveList<Channel>;
}
// test_support.rs
/// Mounts the space hierarchy answer for `space`: its direct children, joined or not.
pub async fn mount_hierarchy(server: &MatrixMockServer, space: &str, children: &[SyncedRoom]);
```

Each list is the SDK's, mapped. Read `spaces/mod.rs`, `spaces/room_list.rs` and `room_list_service/room_list.rs` first.
- **Every list is `reconcile`d** into a vector of our own, so a row that appears is one `Insert` and a row that goes is one `Remove`, whatever the SDK emitted. This is what row animation will hang off later. The SDK's own diffs can't be passed through: `SpaceService` clears and refills its vector on any change, and the room list resets when its filter is set again.
- **`spaces`**: `SpaceService::subscribe_to_top_level_joined_spaces()`; on each batch, the SDK's rows mapped to `Space` and `reconcile`d.
- **`space(id)`**: a `SpaceRoomList` for the space and one for each space among its children, as deep as they go, each paginated to its end. Any of them changing rebuilds a `SpaceTree`, takes its `rows()` and `reconcile`s the list. Those rows are kept as JSON under the custom value `loaf.space_rows.<space id>`; `space(id)` serves those at once, so a cached or offline start shows them, and the live rows replace them when the first answer arrives. The warm-up builds each top-level space that has no rows kept, so that value exists: once per start of the service, when the session wants the sync and it runs and is `Ready` with the server answering (right after the first sync, and on later starts only where a space is missing). Stopping the sync stops it, and the profile asks, so neither runs on a closed store; one cut short runs again on the next start. Rows are kept in memory only once the store has taken them, so rows the store refused are written again. A category whose hierarchy call fails is logged and shows with no channels; only the space's own call failing is an error, which is logged, leaves what is shown, and is tried again after a doubling wait (`retry::next_retry`, 1 s up to 60 s) or sooner when a child list in sync changes.
- **Home's filter**: a closure over the union of every space's descendants from `SpaceService::space_filters()`, re-set on the list's controller whenever `subscribe_to_space_filters()` reports a change: joined, not a space, not in that union.
- **`direct_messages`**: `all_rooms().entries_with_dynamic_adapters(..)` with Home's filter and "is a DM, or has no name", in the SDK's most-recent-first order, mapped to `DirectRoom`, through `group_by_person`, `reconcile`d.
- **`home_rooms`**: the same entries with Home's filter and "not a DM, has a name", mapped to `Channel`, sorted by `rows::sort_by_name` (names compared without case, then by id) and `reconcile`d. The room list's own sorters can't do it: `entries_with_dynamic_adapters` fixes its sort to latest event, recency, then name, which Home's direct messages need, and its name sorter compares with case and without a tie-break.
- **Lifetime:** the three account-wide lists live as long as the service. A space's lists exist only while a `LiveList` from `space(id)` is alive. `space(id)` for a space that isn't joined, and every list on an ended sign-in, is `LiveList::ended()`. Sign-out ends every list.

- [ ] **Step 1: Write the failing integration tests** in `lists.rs`:

```rust
#[tokio::test] async fn the_lists_show_what_synced()              // one fixture account: spaces, a space's rows, direct rows, home rooms
#[tokio::test] async fn the_rail_follows_the_users_space_order()  // m.space_order account data decides, then id
#[tokio::test] async fn a_room_joined_while_subscribed_arrives_as_an_insert()   // on each of the four lists: next() is exactly [Insert { .. }]
#[tokio::test] async fn a_room_left_while_subscribed_leaves_as_a_remove()        // on each of the four lists
#[tokio::test] async fn a_change_elsewhere_sends_no_reset_or_clear()            // joining a space: home lists emit only the removes of rooms that moved
#[tokio::test] async fn unjoined_rooms_come_from_the_hierarchy()  // Channel { joined: false } after the answer
#[tokio::test] async fn a_nested_category_loads_its_own_children()
#[tokio::test] async fn a_spaces_rows_survive_a_restart_offline() // quit, server down, launch: rows() already holds them
#[tokio::test] async fn a_failed_hierarchy_keeps_what_was_shown() // Review Focus 4
#[tokio::test] async fn a_room_in_a_space_is_not_on_home()
#[tokio::test] async fn a_space_that_isnt_joined_is_an_empty_ended_list()
#[tokio::test] async fn signing_out_ends_every_list()
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-core --test integration lists` — expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p loaf-core` — expected: pass.
- [ ] **Step 5: Commit** `feat(core): spaces, a space's rows and Home as live lists`.

### Task 6: The profile, live and available offline; docs; PR 1

**Files:**
- Create: `crates/loaf-core/src/rooms/profile.rs`, `crates/loaf-core/tests/integration/profile.rs`
- Modify: `crates/loaf-core/src/session/state.rs`, `crates/loaf-core/src/rooms/service.rs`, `crates/loaf-core/src/rooms/sdk.rs`, `crates/loaf-core/src/test_support.rs`; the docs already edited on this branch

**Interfaces:**
- Produces:

```rust
impl Account { pub fn profile(&self) -> Profiles; }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct Profile { pub display_name: Option<String> }
pub struct Profiles;   // get() -> Profile; next().await -> Option<Profile>, the current one at once on the first call
```

- The service holds a `SharedObservable<Profile>`, loaded at `new` from the store's custom value `loaf.display_name`. It asks the server (`MatrixClient::display_name`) when sync starts, each time `reachable` goes from `CantReach` to `Reachable`, and whenever a sync update carries an `m.room.member` state event whose state key is the account's own user id. An answer that differs is written to the custom value and published; a failed ask is logged and changes nothing. `Profiles` on an ended sign-in ends. `Account::display_name()` stays as it is.
- `SyncedRoom` gains a setter for the account's own member event, so a test can deliver one.

- [ ] **Step 1: Write the failing tests** in `profile.rs`:

```rust
#[tokio::test] async fn the_name_arrives_once_sync_starts()            // get() is None, then next() is Some("Alice")
#[tokio::test] async fn the_name_is_there_at_once_on_an_offline_start() // relaunch with the server down: get() is Some("Alice")
#[tokio::test] async fn a_name_changed_elsewhere_arrives_while_running() // server now answers "Alicia"; sync delivers the own member event; next() is Some("Alicia")
#[tokio::test] async fn a_name_changed_while_offline_arrives_on_reconnect()
#[tokio::test] async fn a_failed_ask_keeps_the_name()                   // profile 500s: get() unchanged
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-core --test integration profile` — expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `mise run check` — expected: green.
- [ ] **Step 5: Commit** `feat(core): the profile follows the server and is there offline`, then commit the docs (`CLAUDE.md`, `docs/mscs.md`, the three specs, this plan) as `docs(spec): sync and the channel list`.
- [ ] **Step 6: Open PR 1** into `rust` with the Basecamp card's URL in the body; move the card to "Code Review". Pushing needs Chris present.

---

# Part 2: Desktop (PR 2)

File map, all under `crates/loaf-desktop/src/`:

| File | Holds |
|---|---|
| `ui/avatar.rs` | Lowercase room initials; one initial at 24px |
| `ui/list_row.rs` | `ListRow`, `ListSection` |
| `ui/row_list.rs` | `RowList`, `RowListState`: sections and rows on gpui-component's `v_virtual_list` |
| `ui/space_rail.rs` | `SpaceRail`, `RailItem` |
| `ui/progress.rs` | `Progress` |
| `ui/inset_panel.rs` | `InsetPanel`, `Divider`: the card the column and content sit on, and its hairlines |
| `ui/window_chrome.rs` | `TitleBarRow`: the 44px row in the layout that the chrome sits over |
| `bridge.rs` | `SyncModel`, `ListModel<T>` |
| `features/first_sync.rs`, `first_sync/copy.rs` | The first-sync page |
| `features/shell.rs`, `shell/channel_column.rs`, `shell/profile_card.rs`, `shell/copy.rs` | The app |
| `app.rs` | Routing; `features/signed_in.rs` deleted |

Debug labels the tests find things by: `list-row {name}`, `list-row {name} selected`, `list-row {name} muted`, `list-section {label}`, `rail-item {name}`, `rail-item {name} current`, `progress {percent}`, and the existing `icon-button {label}`, banner and button labels.

### Task 7: Avatar follows the design system

**Files:**
- Modify: `crates/loaf-desktop/src/ui/avatar.rs`

**Interfaces:**
- Produces: `Avatar::room(..)` draws its initials lowercase; `AvatarSize::Xs` (24px) draws the first initial only. `initials(name, id)` keeps returning two; the casing and the cut happen where the avatar draws.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn a_rooms_initials_are_lowercase()        // room "Family" -> "fa"; person "chris" stays "CH"
#[test] fn a_24px_avatar_shows_one_initial()       // person "Adalind" at Xs -> "A"; room "Adalind, Myra" at Xs -> "a"
#[test] fn an_emoji_name_stays_whole_at_24px()     // "🍞" -> "🍞"
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-desktop --lib ui::avatar` — expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — expected: pass.
- [ ] **Step 5: Commit** `feat(ui): room initials are lowercase, and a 24px avatar shows one`.

### Task 8: The new `ui/` components

**Files:**
- Create: `ui/list_row.rs`, `ui/row_list.rs`, `ui/space_rail.rs`, `ui/progress.rs`, `ui/inset_panel.rs`
- Modify: `ui.rs` (declare them, add them to the gallery test), `ui/window_chrome.rs`

**Interfaces:**
- Produces:

```rust
// list_row.rs — the design system's List row (components/ListRow/README.md), on gpui-component's `ListItem`
pub enum Lead { None, Icon(IconName), Avatar(Avatar) }      // an avatar is drawn at AvatarSize::Xs
pub struct ListRow;
impl ListRow {
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self;
    pub fn lead(self, lead: Lead) -> Self;
    pub fn selected(self, selected: bool) -> Self;
    pub fn nested(self) -> Self;
    pub fn muted(self) -> Self;                            // not pressable, no hover
    pub fn end(self, control: impl IntoElement) -> Self;   // the trailing control
    pub fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self;
}
pub struct ListSection; impl ListSection { pub fn new(label: impl Into<SharedString>) -> Self; }

// row_list.rs — a scrolling list of sections and rows, built on gpui-component's `List`
// (`list/list.rs`, `list/delegate.rs`): its delegate, sections, virtualised rows,
// selection and up/down keys. Our `ListRow` and `ListSection` are what it draws;
// none of gpui-component's own item look, search field or selection paint shows.
pub enum ListEntry { Section(SharedString), Row(RowSpec) }
pub struct RowSpec { pub key: SharedString, pub name: SharedString, pub lead: Lead, pub nested: bool, pub muted: bool, pub selectable: bool, pub end: Option<RowEnd> }
pub enum RowEnd { DisabledJoin { label: SharedString } }       // the plus the wires draw on an unjoined channel
pub struct RowListState;                                       // the entity a feature holds, as it holds `InputState`
impl RowListState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self;
    pub fn show(&mut self, entries: Vec<ListEntry>, cx: &mut Context<Self>);   // keeps the selection when its key is still there
    pub fn selected(&self) -> Option<&SharedString>;
    pub fn clear_selection(&mut self, cx: &mut Context<Self>);
    pub fn set_room_below(&mut self, room: Pixels, cx: &mut Context<Self>);   // room under the last row for what floats over the foot
}
pub struct RowList; impl RowList { pub fn new(state: &Entity<RowListState>) -> Self; }   // emits nothing; selection is read from the state

// space_rail.rs — the design system's Space rail (components/SpaceRail/README.md)
pub struct RailItem { pub id: SharedString, pub name: SharedString }
pub struct SpaceRail;
impl SpaceRail {
    pub fn new(spaces: Vec<RailItem>) -> Self;
    pub fn current(self, current: Option<SharedString>) -> Self;   // None is Home
    pub fn on_pick(self, handler: impl Fn(Option<&SharedString>, &mut Window, &mut App) + 'static) -> Self;
    pub fn room_below(self, room: Pixels) -> Self;                  // room under the last tile for the foot; space-4 unless set
}

// progress.rs — the design system's Progress, on gpui-component's `Progress`
pub struct Progress; impl Progress { pub fn new(arrived: u32, expected: u32) -> Self; }  // 0 of 0 is empty

// inset_panel.rs
pub struct InsetPanel; impl InsetPanel { pub fn new(content: impl IntoElement) -> Self; }
pub enum Divider { Across, Down }

// window_chrome.rs
pub struct TitleBarRow;   // 44px tall, empty; `HEIGHT` is shared with the chrome
```

- Values come from the design system's pages and the wires: rows `CONTROL_SM` tall, `RADIUS_MD`, `SPACE_2` padding and gap, `SPACE_10` nested; hover `surface_sunken`; selected `neutral_soft` with `ink` at weight 600; muted `ink_muted`; section header `TextStyle::Eyebrow` in `ink_muted`, `SPACE_4` above and `SPACE_1` below, `SPACE_1` above when first; a name that runs out of room ends in an ellipsis; the focus ring sits inside the row's edge. Rail 64px wide, `SPACE_2` between items, `SPACE_1` above and `SPACE_4` below, Home an `IconButton` with the house that is `active` when current, a `SPACE_6` hairline, then one 40px `Avatar::room` per space; the current item has a 4 by 20 `ink` pill on the rail's leading edge. Home and the hairline stay put; the tiles scroll in gpui-component's `overflow_y_scrollbar` (`scroll/scrollable.rs`), whose padding holds the hairline's `SPACE_1` and the `SPACE_2` gap so the top tile's focus ring isn't clipped. The design system's page draws no scrollbar; the rail shows gpui-component's, as the channel column does, only while scrolling. Progress 6px tall, full radius, track `ink` at 20% (gpui-component's `Progress` fixes it), bar `ink`. `InsetPanel` is `surface` with a hairline top and left border in `border` and a `RADIUS_XL` top-left corner.
- `Progress` wraps gpui-component's `Progress` (`value`, `color`), giving it the design system's height, track and bar colours. The percentage handed to it is computed where the lints allow.
- Icons: house, hash and plus by their names in gpui-component's `IconName`; a missing one is added as an SVG under `assets/` and served through `ui/assets.rs`.

- [ ] **Step 1: Write the failing tests** (in each module, with `themed_window`):

```rust
// list_row.rs
#[gpui::test] fn a_row_is_32_px_tall_and_shows_its_name()
#[gpui::test] fn a_selected_row_says_so()                    // debug label "list-row general selected"
#[gpui::test] fn a_muted_row_ignores_a_click()               // counter stays 0
#[gpui::test] fn a_click_runs_the_handler()
#[gpui::test] fn a_long_name_stays_inside_the_row()          // Review Focus 5: 200-char name, row width == column width
#[gpui::test] fn the_first_section_sits_closer_to_the_top()
// row_list.rs
#[gpui::test] fn sections_and_rows_draw_in_order()
#[gpui::test] fn clicking_a_row_selects_it()                 // state.selected() is its key; "list-row general selected"
#[gpui::test] fn a_muted_or_unselectable_row_cant_be_selected()
#[gpui::test] fn down_and_up_move_the_selection_past_sections()
#[gpui::test] fn showing_new_entries_keeps_a_selection_that_is_still_there()
#[gpui::test] fn a_thousand_rows_draw_only_what_fits()       // row 900 has no debug bounds until scrolled to
// space_rail.rs
#[gpui::test] fn home_is_current_with_no_space_picked()      // "rail-item Home current"
#[gpui::test] fn picking_a_space_reports_its_id()
#[gpui::test] fn the_rail_is_64_px_wide()
// progress.rs
#[gpui::test] fn the_bar_fills_its_share()                   // 130 of 310 -> bar width is 130/310 of the track, within 1px
#[gpui::test] fn nothing_expected_is_an_empty_bar()
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-desktop --lib ui` — expected: fail.
- [ ] **Step 3: Implement,** each after reading its gpui-component counterpart and its design system page.
- [ ] **Step 4: Run** — expected: pass, both appearances in the gallery test.
- [ ] **Step 5: Commit** `feat(ui): list row, row list, space rail, progress and the inset panel`.

### Task 9: The bridge's models

**Files:**
- Modify: `crates/loaf-desktop/src/bridge.rs`

**Interfaces:**
- Consumes: `Rooms`, `SyncStates`, `LiveList<T>` from Part 1.
- Produces:

```rust
impl Bridge {
    pub fn sync_model(rooms: &Rooms, cx: &mut App) -> Entity<SyncModel>;
    pub fn list_model<T: Clone + Send + Sync + 'static>(list: LiveList<T>, cx: &mut App) -> Entity<ListModel<T>>;
    pub fn profile_model(account: &Account, cx: &mut App) -> Entity<ProfileModel>;
}
pub struct ProfileModel; impl ProfileModel { pub const fn profile(&self) -> &Profile; }
pub struct SyncModel;  impl SyncModel  { pub const fn state(&self) -> &SyncState; }
pub struct ListModel<T>; impl<T> ListModel<T> { pub fn rows(&self) -> &[T]; }
```

All three follow `SessionModel`: a task awaits `next()`, updates the entity and notifies; it stops when the entity is gone or the source ends.

- [ ] **Step 1: Write the failing test** in `tests/integration/channel_list.rs` (new; declare in `main.rs`; extend `support.rs`'s `Homeserver` with `mount_synced_account(&[SyncedRoom], total)` built on `loaf_core::test_support`):

```rust
#[gpui::test] fn a_list_model_follows_its_list(cx)   // sign in, sync two rooms, then a third: ListModel::rows() grows to 3
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-desktop --test integration channel_list` — expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — expected: pass.
- [ ] **Step 5: Commit** `feat(desktop): the bridge follows sync and the live lists`.

### Task 10: The first-sync page and routing

**Files:**
- Create: `features/first_sync.rs`, `features/first_sync/copy.rs`
- Modify: `app.rs`, `features.rs`; delete `features/signed_in.rs`

**Interfaces:**
- Consumes: `SyncModel`, `Progress`, `Banner`, `Heading`, `Logo`, `Button`, `TitleBarRow`.
- Produces: `FirstSync::new(account: Account, sync: Entity<SyncModel>, cx)`; `Page::FirstSync(Entity<FirstSync>)` and `Page::Shell(Entity<Shell>)` replace `Page::SignedIn`. `Root` observes the session and, while signed in, the sync model: `Gathering` and `Unsupported` show first sync, `Ready` the shell (except while the first-sync page is signing out: it stays until sign-in replaces it, showing what it last showed) (Task 11 supplies `Shell`; until then route `Ready` to a `Shell` that is an empty `Surface`).
- Layout, from the wires: `TitleBarRow`, then centred with `SPACE_4` between: the app icon at 64px (`Logo` app icon), `Heading::new(TextStyle::DisplayMd, "Your loaf is").emphasis("rising")`, `Progress` 280px wide, the count in `BodySm` muted, then "sign out" as a small ghost button. `CantReach` adds a warning `Banner` 320px wide under the count. `Unsupported` shows the app icon, a danger `Banner` 420px wide, and "sign out" as an outline button; no heading, bar or count. Sign-out is `account.sign_out()`, the button disabled while it runs, as `signed_in.rs` did.
- `copy.rs`: `rooms_arrived(arrived, expected)`, `connecting_to(server)`, `cant_reach(server)`, `TRYING_AGAIN`, `cant_sync_with(server)`, `lacks_feature(server, feature)` giving "{server} doesn't support Simplified Sliding Sync (MSC{n}).", `SIGN_OUT`.

- [ ] **Step 1: Write the failing tests:** unit tests for `copy.rs` (each sentence exact), and in `tests/integration/channel_list.rs`:

```rust
#[gpui::test] fn signing_in_shows_the_first_sync_page(cx)        // heading "Your loaf is rising", "connecting to {host}"
#[gpui::test] fn the_count_follows_the_rooms(cx)                 // "1 of 3 rooms" then the shell replaces the page
#[gpui::test] fn a_server_that_drops_shows_the_warning_banner(cx)// "can't reach {host}", "Trying again."; the bar is still there
#[gpui::test] fn an_unsupported_server_says_which_feature(cx)    // "can't sync with {host}", "{host} doesn't support Simplified Sliding Sync (MSC4186)."
#[gpui::test] fn sign_out_on_the_first_sync_page_returns_to_sign_in(cx)
#[gpui::test] fn a_stored_session_that_synced_opens_the_shell_at_once(cx) // no first-sync page on the second launch
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-desktop` — expected: the new ones fail; fix `tests/integration/app.rs` and `sign_in.rs` where they looked for the old placeholder.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — expected: pass.
- [ ] **Step 5: Commit** `feat(desktop): the first-sync page, and routing on the sync state`.

### Task 11: The shell

**Files:**
- Create: `features/shell.rs`, `features/shell/channel_column.rs`, `features/shell/profile_card.rs`, `features/shell/copy.rs`

**Interfaces:**
- Consumes: Tasks 8 and 9; `Rooms`; `ProfileModel`; `Account::user`.
- Produces: `Shell::new(account: Account, sync: Entity<SyncModel>, window, cx)`.
- **State the shell owns:** the picked space (`None` is Home) and one `RowListState` for the column, which holds the selected row's key. It opens on Home with nothing selected. Picking a space replaces the open space's `ListModel` with one from `rooms.space(id)` and clears the selection. When the open space leaves `rooms.spaces()` (left here or on another device), the shell opens Home. Whenever a list model changes, the column maps its rows to `ListEntry`s and calls `show`.
- **Layout, from the wires:** `TitleBarRow`; below it a row: `SpaceRail` from `rooms.spaces()`, then `InsetPanel` holding the 260px channel column, a `Divider::Down`, and the content. The column is a `TitleLg` heading (the space's name, or "home") over a `Divider::Across`, then a `RowList` with `SPACE_2` padding. Scrolled to the end, the last row sits `SPACE_2` above the foot (the profile card, and the problem banner when it shows): the shell measures the foot as it draws and, once that draw ends (`cx.defer`: a redraw asked for mid-draw is dropped), hands the room to `RowListState::set_room_below` and the rail; until the first measure each list keeps its own default. A list scrolled to its end stays at its end as the room changes (gpui-component's `scroll_to_bottom`). The content is "Pick a channel." (a space) or "Pick a conversation." (Home), centred, muted.
- **Entries:** `SpaceRow::Channel` is a row with the hash; unjoined is `muted` with `RowEnd::DisabledJoin` labelled "Join {name} (not available yet)". `SpaceRow::Category` is a section of its path joined with " / ". Home is the section "Direct messages", the direct rows, the section "Rooms", the home rooms; a section with no rows isn't drawn. `Conversation` leads with `Avatar::person` or `Avatar::room` by its kind; `Person` leads with `Avatar::person` and is not selectable; `Nested` is `.nested()` with the room's name or "direct message".
- **Profile card and problem banner:** absolutely placed at the bottom left over the rail and column, `SPACE_2` in from the left and bottom, as wide as rail plus column less `SPACE_4`. The card is `Card` small, elevated: `Avatar::person` at `Sm`, the display name in `TitleSm` from `ProfileModel` (the user id's local part while it is `None`), the user id in `Code` muted. It has no click. Above it, with `SPACE_2` between, a warning `Banner` "can't reach {server}" / "Trying again." while the sync state's `reachable` is `CantReach`.

- [ ] **Step 1: Write the failing tests** in `tests/integration/channel_list.rs`, against one fixture account (spaces Family, Games, Loaf; Loaf with welcome, general, a Projects category with an unjoined infra and a nested Archive; two direct rooms with one person, one with another, a group chat, two home rooms):

```rust
#[gpui::test] fn the_app_opens_on_home(cx)                      // "rail-item Home current"; sections "Direct messages", "Rooms"; "Pick a conversation."
#[gpui::test] fn home_lists_people_and_rooms(cx)                // the person with two rooms shows a label and two nested rows, one "direct message"
#[gpui::test] fn picking_a_space_shows_its_channels(cx)         // heading "Loaf"; rows in order; "list-section Projects / Archive"; "Pick a channel."
#[gpui::test] fn an_unjoined_channel_is_muted_with_a_disabled_join(cx) // "list-row infra muted"; clicking the plus changes nothing
#[gpui::test] fn selecting_a_row_marks_it_and_nothing_more(cx)  // "list-row general selected"; content text unchanged
#[gpui::test] fn switching_space_clears_the_selection(cx)
#[gpui::test] fn the_profile_card_shows_the_name_and_id(cx)
#[gpui::test] fn a_name_changed_elsewhere_updates_the_card(cx)   // the card reads "Alicia" without a restart
#[gpui::test] fn losing_the_server_shows_the_problem_banner_and_back(cx)
#[gpui::test] fn a_room_joined_while_open_appears(cx)
```

- [ ] **Step 2: Run** `cargo nextest run -p loaf-desktop --test integration channel_list` — expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `mise run check` — expected: green.
- [ ] **Step 5: Commit** `feat(desktop): the spaces rail, the channel column and the profile card`.

### Task 12: Look at it running, PR 2

- [ ] **Step 1:** `pgrep -fl "Loaf Chat"`: the debug build shares its data with the installed app, so never run both. Then `mise run desktop`.
- [ ] **Step 2:** Against a real account, screenshot each of these in light and dark on macOS and compare with its wire: first sync counting, the shell on Home, a space with categories and an unjoined channel, a selected row, the problem banner (network off). Fix what differs.
- [ ] **Step 3:** Update the spec for anything that changed while building, in the same commit as the change.
- [ ] **Step 4: Open PR 2** stacked on PR 1, with the Basecamp card's URL and the screenshots.

## Left open on purpose

- Whether the page change from first sync to the shell uses the kit's page animation: the wires don't show one, so the shell replaces the page as sign-in's pages replace each other today.
