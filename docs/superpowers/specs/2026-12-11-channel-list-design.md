# Sync and the channel list

Phase 2 of the rewrite (architecture spec, "Order of work"), on desktop:
`loaf-core` syncs and reports the account's spaces and channels as live
lists, and the GPUI app shows them. It builds on `rust` with the design system kit (#36) in it.

Wires: the "Channel list" and "First sync" pages of
[Loaf Chat wires](https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf). The
wires are the scope: what they don't show isn't built.

## Why

After sign-in the app shows a placeholder. Nothing syncs, so nothing about
the account can be shown. This step starts sync and puts the first real
screen behind sign-in: the list of spaces and channels every later feature
(timeline, unread state, calls) hangs off.

## Goals

- Sync starts after sign-in or restore and keeps running.
- The first sync shows a loading page with real progress, then the app.
  Every later start opens the app at once from what is stored.
- The app shows spaces on a rail and the open space's channels beside it,
  grouped by category; Home shows what is outside every space.
- `loaf-core` reports all of it already shaped for a sidebar, so neither
  app re-derives Matrix rules.

## Non-goals

| | Where it goes |
|---|---|
| Opening a channel, the timeline | Timeline |
| Unread and mention badges | Their own slice |
| Joining a channel (the icon is drawn, disabled) | Later |
| Invites; rooms you haven't joined outside a space | Later |
| Signing out from inside the app | A later feature draws it |
| Avatars from the server | Media; this step draws initials |
| Folding categories, reordering, creating anything | Later |
| Animating rows in and out | Later; the lists arrive as diffs so it can |
| iOS | Its own step; the API here crosses UniFFI unchanged |

## Anti-goals

- An error that hides what failed. Errors name the server and the cause in
  real terms (CLAUDE.md, Product).
- A state with no way forward. The loading page always offers sign out.
- Matrix rules in a view: what counts as Home, how categories nest, how
  rows are ordered.

## Constraints

- Rust only. Workspace lints as they stand; `mise run check` green.
- matrix-sdk stays at 0.19.1; `matrix-sdk-ui` joins it at the same version.
- Feature code uses Loaf's `ui/` components only: it reads no token,
  sets no font, size, colour or radius, and draws nothing with
  gpui-component's widgets (holding state a Loaf component runs on, such
  as `InputState`, is fine). `ui/` components build on gpui-component where it makes
  sense, are named for the design system's component and are built to
  its page. Read gpui-component's source (`sidebar`, `avatar`,
  `progress`, `list`, `icon`) before writing one (docs/agent-lessons.md).
- No SDK type crosses the core's boundary.

## Approaches

1. **One finished sidebar value.** The core publishes the whole tree and
   republishes it on change. Simple views; every space is built up front,
   and the app has to diff two values to learn which row is new.
2. **A live list per level (chosen).** The core exposes separate diffed
   lists; the app subscribes to the ones on screen. A new room arrives as
   an insert, so rows can animate in later; only the open space is built;
   it matches the SDK's own lists and the architecture spec. The cost is
   several subscriptions, and flat lists whose row kinds stand in for the
   tree.
3. **Flat rooms with parent ids, assembled by each app.** Dropped: it puts
   Matrix rules in both apps.

Chris chose 2 for the row animations it allows and for building only the
open space.

### What is already there

The lists are matrix-sdk-ui's, mapped into the core's row types:
`SyncService` (offline mode) for sync, `RoomListService` for the room count
and for Home's rooms and direct messages, and `SpaceService` with its
`SpaceRoomList` for the rail and for a space's children, joined or not. The
core adds only what those don't do: a space's rows, its categories and
channels in one list, deciding what is on Home, grouping one person's several
direct rooms, and keeping a space's last rows for an offline start. It
also loads a space again when sync shows its children changed, since the
SDK's list only updates the rows it already holds. On
desktop the channel column is gpui-component's `v_virtual_list`, scrollbar
and up and down key bindings drawing Loaf's rows, and the progress bar is
gpui-component's `Progress` (so its track is `ink` at 20%). Its `List` is
not used: it gives every section a header slot of one height and lets
every row be picked, and the column has channels with no header, headers
of two spacings, and rows that can't be picked. Its `Sidebar` is not used: it draws its
own rows, and the design system fixes ours. A row is gpui-component's `ListItem`,
whose hover and selected fills the theme sets to the design system's.
Its `Separator` is not used for the hairlines: it draws its line
absolutely in a box that takes no space. The plan carries the full
table.

## What the user sees

### First sync

Shown in place of the app when a session has never finished a sync on this
device.

- The title bar row, then centred: the app icon, "Your loaf is *rising*",
  a progress bar, a count ("130 of 310 rooms"), and a "sign out" button.
- The bar is rooms arrived out of rooms the server says the account has.
  Until that number is known the bar is empty and the count reads
  "connecting to loaf.moe".
- The app replaces the page once every room has arrived.
- If the server can't be reached, the design system's warning banner
  appears under the count: "can't reach loaf.moe" with "Trying again."
  beneath, the same banner the app shows. The bar keeps its place and
  carries on when the connection returns. The kind of connection failure
  is not shown.
- A server without Simplified Sliding Sync ends here: a danger banner
  titled "can't sync with loaf.example" with the line "loaf.example doesn't
  support Simplified Sliding Sync (MSC4186).", and a "sign out" button.

### The app

The look follows the Loaf design system (its tokens, components and voice);
the wires in the "Loaf Chat wires" canvas are drawn with it.

- **Title bar.** A 44px row across the window in the `bg` colour, holding
  only the window controls. It is always there, on a tiling Linux desktop
  too, where it is empty.
- **Frame.** The title bar and the spaces rail share `bg`. The channel
  column and the content sit on one `surface` card whose top-left corner
  is rounded; it runs to the window's right and
  bottom edges.
- **Rail.** The design system's Space rail: Home first (a round icon
  button with a house), a rule, then one rounded-square avatar per
  top-level space you've joined, in the order you've given your spaces
  (the SDK reads it from your account, so it matches your other clients),
  showing its two initials, lowercase. The selected one has an `ink` pill at the rail's left
  edge; Home also takes the icon button's active fill. A focused tile
  shows the `focus` ring. Home and the rule stay put; with more spaces
  than fit, the tiles scroll, and the last one scrolls clear of the
  profile card.
- **Channel column.** The space's name (or "home") as a left-aligned
  `title-lg` heading, then the rows, which are the design system's List
  row. Section labels are left-aligned `eyebrow`. Channels lead with the
  hash icon; a person leads with a round avatar and a group chat with a
  rounded-square one, each 24px with one initial. The selected row is
  `neutral-soft` with `ink` text; a focused row shows the `focus` ring
  inside its edge.
- **Content.** "Pick a channel." (or "Pick a conversation." on Home).
  Selecting a row highlights it and nothing more.
- **Profile card.** An elevated card floating over the rail and the
  channel column at the bottom left: round avatar, display name, user id. It is
  not a control. Both lists leave room under their last row for it and
  the problem banner when that shows, so the last row scrolls clear of them.
  A column scrolled to its end when the banner shows stays at its end, so
  its last row moves up clear of the banner.
- **Problem banner.** Stacked above the profile card, the same width: the
  design system's warning banner. This step has one: "can't reach loaf.moe"
  with "Trying again." beneath. It shows while the server can't be reached and goes when it can.
- The app opens on Home with nothing selected. Selection is the app's.
- When the open space leaves the rail (the account left it, here or on
  another device), the app goes Home.

### A space's rows

- Channels directly in the space come first, with no label.
- Each space inside it is a category: a label, then its channels. A
  category inside a category gets its own label with its path ("Projects /
  Archive"); channels never indent deeper.
- Order within a level is the SDK's, which is Matrix's own: the space
  admin's `order` first, then the order rooms were added. Categories
  follow the same rule among themselves, a parent before its children.
- A category with no channels still shows its label, so the list shows
  everything the space holds.
- A channel you haven't joined shows in place, muted, with a disabled join
  icon at the right of its row. A category you haven't joined shows as a
  muted label with its channels muted beneath it.
- A room in two spaces shows in both. Invites don't show.
- A space or room with no name, or one made only of whitespace and
  invisible characters, shows its room id, on the rail, in a space and on
  Home alike.

### Home's rows

Home holds every joined room that none of your joined spaces lists as a
child. Only synced state decides it: a joined room whose only parent is a
category you haven't joined is on Home, and also shows in the space under
that muted category.

- **Direct messages**, most recent activity first.
  - A room is a person's when `m.direct` names it a direct message with
    exactly one user, or when it has no name, `m.direct` doesn't name it,
    and its only members (joined or invited) are you and one other person.
    The second case covers a room the other side created, which `m.direct`
    lists only if the client that joined it wrote it there. Core reads the
    SDK's `active_members_count()` and `heroes()` for it and writes no
    `m.direct`. The count includes service members (MSC4171 member hints),
    so a room holding you, one person and a service member is a group
    chat.
  - A person with one such room is one row: their name.
  - A person with several is their name as a label row, then each room
    nested under it, labelled with the room's name, or "direct message"
    when it has none.
  - Any other room with no name is a group chat: one row labelled with the
    people in it.
- **Rooms**: named rooms, by name.

## Core

Everything here hangs off the signed-in handle, so it exists only while an
account is signed in: `account.rooms()` returns a `Rooms` handle. Once the
account has been signed out, every call on `Rooms` and `account.profile()`
returns `Err(Ended)`, and what they handed out before has ended.

### Sync

Sync starts when an account becomes signed in (sign-in or restore) and the
app is in the foreground, and stops before the store closes (background,
sign-out), waiting at most 5 s for it so a sync that won't stop never
holds up the store closing or a sign-out. The desktop app reports
background only as it quits, so on desktop sync runs for as long as the
app does, window hidden or not. The Matrix adapter runs `SyncService` with
offline mode on.

`rooms.sync()` is one observable, in the shape of `SessionStates`
(`get`, `next`):

| State | Meaning |
|---|---|
| `Gathering { progress, reachable }` | The first sync on this device. `progress` is `None` until the server has said how many rooms there are, then `{ arrived, expected }`. |
| `Ready { reachable }` | A sync has finished on this device, now or on an earlier start. The lists below are complete enough to show. |
| `Unsupported { server, feature }` | The server lacks something Loaf requires. `feature` is an enum with one variant today, Simplified Sliding Sync, which carries its MSC number. |

`reachable` is `Reachable` or `CantReach { server }`;
`reachable.unreachable_server()` is that server, or `None`. A sync that stops
for any other reason is restarted by the core with backoff and reported as
`CantReach` for as long as it isn't running; the cause is logged.

Before the first sync on a store the core asks the server's `/versions`
whether it has Simplified Sliding Sync, and nothing syncs until it has
answered. A server that doesn't answer is `CantReach` and is asked again,
waiting longer each time. A server that says no is `Unsupported`, and is
asked again each time sync starts (a launch, or coming back to the
foreground), so a server that gains sliding sync starts syncing then.

`expected` is the count the server gives for the SDK's all-rooms list and
`arrived` the entries that list holds, so both count every kind of room on
it, spaces and invites included. `Gathering` becomes `Ready` when `arrived`
reaches `expected`, compared as "at least" against the latest `expected`,
so a count that moves mid-sync can't strand the page. That it has happened
is kept with the store, so a later start goes straight to `Ready`.

### The lists

Each is a live list: subscribing returns the rows now and a stream of
batched diffs (eyeball-im, as the architecture spec sets). Rows are the
core's own immutable values.

| Call | Rows |
|---|---|
| `rooms.spaces()` | `Space { id, name }`: top-level joined spaces, in the user's space order. |
| `rooms.space(id)` | `SpaceRow`: `Category { id, path, joined }` (`path` is its name after its parents') or `Channel { id, name, joined }`, in display order. |
| `rooms.direct_messages()` | `DirectRow`: `Conversation { room, name, kind }` (a person's only room, or a group chat; `kind` says which, since the two are drawn differently: `Person { user }` carries the person, so the app colours their avatar by their user id here and on their label, or `Group`), `Person { user, name }` (the label over several rooms), `Nested { room, name }` (`name` is `None` for a room without one; the app says "direct message"). |
| `rooms.home_rooms()` | `Channel { id, name, joined }`. |

- Every rule in "A space's rows" and "Home's rows" is the core's. The
  apps draw rows in the order given.
- A space's list is built and kept up to date only while something is
  subscribed to it.
- A space's rows come from the SDK's list of that space's children, which
  asks the server's space hierarchy, and one such list per category. The
  core keeps the rows it last showed for each space with the store and
  serves them at once on subscribe (so they show on a cached start and
  offline); the live rows replace them when the server answers. After the
  first sync the core builds every joined space's rows once so they are
  kept; a build cut short by the app going to the background or quitting
  runs again on a later start for the spaces still missing.
- A category the server won't describe shows with no channels. When the
  space's own hierarchy fails, what it showed stays and the core asks
  again, waiting longer each time (1 s up to a minute), so a space opened
  offline fills in once the server answers.
- `rooms.space(id)` for a space that isn't joined yields an empty list
  that ends.
- A room id is whatever ruma takes as one: text that starts with `!` and
  holds no NUL. `RoomId::try_from` reads the text as given.
- A direct room is named by the people the server picks for it (its
  heroes), with the account itself left out when a server lists it.

### Profile

The profile card needs the display name without a network round trip on a
cached start, and it follows a name changed on another device while the
app is open. `account.profile()` is an observable in the shape of
`SessionStates` (`get`, `next`) carrying `Profile { display_name }`. It
starts from the name the core kept with the store, so a cached or offline
start has it at once. The core asks the server for the name when sync
starts, each time sync comes back after `CantReach`, and whenever sync
delivers the account's own member event (a name change reaches every joined
room that way, on any server); a different answer is kept with the store
and then published. A name the store won't take is not published, so what
shows is always what a later start shows; the next ask writes it again.
`profile.shown_name(user)` is the name the account shows: its display name,
or the user id's local part until one is known, the rule a person's name
in the direct messages follows.

### Errors and MSCs

`docs/mscs.md` gains MSC4186 (Simplified Sliding Sync), required of the
homeserver, brought in by this feature.

## Desktop

- **`app.rs`** routes: signed out → sign-in; signed in and `Gathering` or
  `Unsupported` → the first-sync page; `Ready` → the shell. A first-sync
  page that is signing out stays until sign-in replaces it, even if the
  sync finishes meanwhile; it keeps showing the count and bar it last
  showed.
  `features/signed_in.rs` is deleted.
  An account signed out before its page could be built (its handles answer
  `Err(Ended)`) leaves the window blank until the session reports signed
  out, which shows sign-in. A shell whose account is signed out as a space
  or Home is picked keeps what it shows.
- **`bridge.rs`** turns `rooms.sync()` and `account.profile()` into
  entities like `ObservedSession`: all three are one `Latest<T>`, holding the
  value the core published last. Each live list becomes an entity holding a
  `Vec` it applies diffs to.
  The sync's and the profile's entities are `Err(Ended)` for an account
  already signed out.
  The open space's entity is replaced when the selection changes.
- **`features/first_sync/`** and **`features/shell/`** (rail, channel
  column, profile card, problem banner) hold views and UI state: the selected space
  and row.
- **`ui/`** already holds the design system's tokens and its Avatar,
  Banner, Button, Card, IconButton, Heading, Logo and Text; the shell and
  the first-sync page use those. It gains what the wires need and nothing
  more: the Space rail, the List row and its section header, a row list
  (sections and rows on gpui-component's `v_virtual_list`, scrollbar and
  up and down key bindings, with picking a row our own), Progress,
  and the title bar row. Avatar changes to match the design system as it
  now stands: a room's or space's initials are lowercase, and a 24px
  avatar shows one initial. The existing `WindowChrome` keeps supplying the
  controls and window dragging; the new row is where it sits in the shell
  and on the first-sync page. Sign-in is unchanged.
- Rows show a hover wash on desktop.

## Tests

- **Core, pure:** the row rules, as functions from room summaries to rows:
  category paths, ordering, unjoined rows, a room in two spaces, what Home
  holds, a person with one room and with several, group chats.
- **Core, on `MatrixMockServer`:** `Gathering` progress to `Ready`; a
  later start is `Ready` at once; `CantReach` and back; `Unsupported`; a
  room joined while subscribed arrives as an insert; unjoined rows served
  from the cache while the server is down.
- **Desktop, `TestAppContext`:** each route; the first-sync page's count,
  can't-reach banner and unsupported text; the rail, rows, labels, muted
  rows and banner, asserting on what is drawn.
- By running the app: both appearances, on macOS, against a real account.

## Order

Two stacked PRs, as sign-in was: core (sync and the lists), then desktop.

## Left to the builder

- The exact Rust names and module layout in `loaf-core`, within the shapes
  above and `docs/rust-style.md`.
- How "a sync has finished" and the per-space cache are kept with the
  store (the SDK store's custom values are the likely place), provided
  sign-out wipes them.
- How unsupported sliding sync is detected before sync starts.
- What each new `ui/` component builds on from gpui-component.
- Pixel values not fixed by the wires.

## Calls made while writing this

Marked so Chris can overrule them:

- An unjoined category shows as a muted label with its channels muted
  beneath it.
- Avatars are initials until media lands, filled from the design system's
  five avatar pairs, picked by id, by `ui/`'s Avatar: uppercase for
  people, lowercase for rooms and spaces, two letters, or one at 24px.
- After the first sync, every joined space's contents are fetched once in
  the background to warm the cache.
- A sync that stops for a reason other than reachability shows as "can't
  reach", with the cause in the log only.
- Rows have a hover wash on desktop.
- The rail's spaces and a space's channels are in the SDK's order.
- Whether a room is on Home depends only on synced state (see "Home's
  rows"), never on the fetched hierarchy.
- The loading count includes spaces and invites, since it is the server's
  own count for the account's room list.
