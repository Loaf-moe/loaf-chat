# Messages in a channel

Date: 2026-12-19
Status: approved by Chris, 2026-12-19
Wires: the "Messages" page of the Loaf Chat wires canvas
(https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf#page-messages)
Component spec: Message, in the Loaf design system
(https://claude.ai/artifact/VLqWvdRRxLSKTmU7Gy7Bkx)

## Why

Picking a channel leaves the main pane on "Pick a channel." The app lists
rooms and shows nothing in them. This slice makes picking a row show that
room's messages, so the desktop app can be read with.

## Goals

- Picking any row the column lets you select (a channel, a Home room, a
  direct message) shows that room's messages in the main pane.
- The pane opens at the newest message and loads older ones as you scroll
  up.
- Text, notice and emote messages read as text. Every other event shows as
  its raw JSON.
- `loaf-core` reports a room's messages as rows ready to draw, with a
  strong type for each kind it understands and one catch-all for the rest.

## Non-goals

- Editing or deleting messages.
- Reactions and threads as features: no reaction pills, no thread view.
- Images, files, audio, video, stickers, polls and locations as anything
  but raw JSON.
- Rendering a message's HTML copy. Links are not clickable.
- Avatar pictures. Avatars are initials, as in the channel list.
- Read receipts, the read marker, unread counts, typing notices.
- Search.
- Time and date formats other than the ones in "What the user sees".
- The iOS app.

## Anti-goals

- An event that is silently missing. Whatever the room holds that is not
  folded into another message (see "Events that change another message")
  has a row.
- A special case per unsupported payload. Anything the slice doesn't draw
  goes down one path: raw JSON.
- Run or day rules written in the desktop app. They live in core, once.
- An SDK type in core's public API.

## Constraints

- `CLAUDE.md`'s design rules: rich typed errors, types that construct
  themselves, conversions through `From`, features drawn only with `ui/`
  components, every on-screen string in `messages.rs`.
- `docs/rust-style.md` and the workspace lints.
- Only what the wires show is built.
- matrix-sdk and matrix-sdk-ui stay at 0.19.1, gpui-component at 0.11.0.

## Approaches

1. **Core reports finished rows (picked).** Core turns the SDK's timeline
   into rows ready to draw (day, message that leads a run, message that
   continues one, emote) and reports them as a `LiveList`, the shape the
   channel list uses. The app draws each row and asks for older ones. The
   run and day rules are written once and iOS reuses them.
2. **Core reports bare events.** Core reports each event; each app works
   out runs and days. Core is smaller; the rules are repeated per app.
3. **Core republishes the whole history on each change.** Least code in
   core; the app must diff to keep its scroll position, and long channels
   resend a lot.

Chris picked 1.

### What is already there

- **matrix-sdk-ui's `Timeline`** (`TimelineBuilder`, `subscribe`,
  `paginate_backwards`, `live_back_pagination_status`): a room's items as
  batched `VectorDiff`s, edits applied to their message, reactions
  aggregated onto theirs, date dividers inserted per local day (it uses
  `chrono::Local`), the sender's profile on each item, each remote event's
  JSON (`original_json`), and back-pagination with a persistent event
  cache. Its default event filter drops custom message types and custom
  event types; `add_failed_to_parse` and `event_filter` change that.
- **Core's `LiveList` and `reconcile`** (`rooms/live_list.rs`): a list's
  rows now and each batch of inserts, removes and sets, and a function
  that turns a freshly computed `Vec` of keyed rows into those diffs.
- **Core's `Unreachable` and `Refusal`** (`session/error.rs`): why a
  server gave no answer, and a server's refusal kept whole. `ProfileError`
  shows the shape a load error takes.
- **Core's `retry.rs`**: the backoff the sync restart uses.
- **gpui-component's `MessageScroller` and `MessageScrollerState`**: a
  virtual list for a transcript built on GPUI's `list`. Rows are measured,
  so wrapped text works. It follows the tail, keeps the scroll anchor when
  rows are prepended (`prepend`, `splice`), remeasures rows
  (`remeasure_items`), and has a scrollbar and an optional jump button.
- **Desktop `ui/`**: `Avatar` (initials, colour by id, 40px and 24px),
  `Text` and `SelectableText` in the type styles, `Banner`, `RowListState`
  with `selection()`. Lora italic is already embedded (`ui/fonts.rs`).
- **Desktop `bridge.rs`**: `Bridge::observe_rows` holds a `LiveList` as an
  entity and `keep_current` applies a core observable to one.

Our code is the gap: the mapping from timeline items to rows, the load
states, the desktop components for a message, the loading loaf, and the
pane.

## What the user sees

All of this is drawn on the wires' Messages page, light and dark.

### The pane

- A 52px header: the picked row's lead (a hash for a channel or room, the
  person's 24px avatar for a direct message) and its name in `title-md`,
  with a hairline under it.
- Under it the messages, newest at the bottom. The pane opens scrolled to
  the newest message and stays there as new messages arrive. Scrolled
  elsewhere, it stays where it is.
- Picking another row replaces the pane with that room's. Picking nothing
  (opening another space or Home) returns to "Pick a channel." or "Pick a
  conversation."

### Messages

- **No bubbles.** Every message sits on the left, the account's own
  included: a 40px round avatar, then the name in `title-sm` and the time
  in `caption`, then the text in `body`. Text wraps and keeps its line
  breaks. People's text and emoji are shown whole.
- **Runs.** One person's string of messages shows the avatar, name and
  time once, on the first. A run ends when someone else speaks, when a day
  label falls between two messages, or at an emote. Nothing else ends it;
  there is no time rule.
- **Time** is the local time on a 12-hour clock: "9:12 AM".
- **Day labels.** Each day that has messages opens with a label in
  `eyebrow` with a hairline to its right: "Today", "Yesterday", or the
  date written "Dec 10, 2026". Days are local days.
- **Text and notices** (`m.text`, `m.notice`) show their formatted body
  when they carry Matrix HTML (`org.matrix.custom.html`) with anything
  left to show, else their plain-text body. Formatted text keeps the
  spec's tags and attributes, drops the reply fallback, scripts and
  styles, shows an image as its alt text, and links only to http, https
  and mailto; a link opens in the browser. A plain-text body's http and
  https links are links too, without the punctuation after them or a
  closing bracket they didn't open.
- **Spoilers** (`<span data-mx-spoiler>`) draw covered by an `ink-muted`
  block the width of their words, after their reason in italics when the
  sender gave one. A click on the block shows that spoiler alone, for as
  long as Loaf runs, the room left and opened again included; an edit
  covers it again; someone it mentions being renamed doesn't. A link
  inside a covered spoiler is only its words until it shows.
- **Mentions** (a matrix.to link or `matrix:` URI to a person) draw as a
  pill: `accent-strong` on `accent-soft`, rounded, reading "@" and the
  name the person goes by in the room now, from the room's state and the
  renames, joins and leaves since, or the link's own words when Loaf
  knows no name, or their id when the link has none. A mention inside a
  spoiler is only its words. A mention of you is solid `accent` with
  `on-accent` text.
- **Sent mentions**: a message Loaf sends links each person it mentions
  (`https://matrix.to/#/@user`, reading their name) and names them in
  `m.mentions`. Every sent message carries `m.mentions`, empty when it
  mentions nobody, so a name in plain words pings no one. An `@` that
  starts the text or follows what is no letter or digit, followed by
  someone's id, name or username (case ignored, longest wins, ending at
  the end or what is no letter or digit), is a mention of them, whether
  picked from the suggestions or typed.
- **Suggestions**: typing `@` in the message box shows a Menu of up to 8
  people `space-1` over the box: those who spoke in the loaded messages,
  latest first, then the room's other members by name, you included, each
  matched on the start of a word of their name or their username. Up and
  down move the highlight, Enter or Tab or a click puts `@Name ` in the
  box, Escape puts them away until another `@`. A nameless person goes in
  as their id.
- **Click to mention**: a click on a sender's name or avatar, a mention
  pill, or the name in an emote puts `@Name ` in the message box at its
  cursor, with a space before it unless the cursor starts a word, and
  focuses the box. A press that moves more than 4px before its release
  selects instead. A pill links to `https://matrix.to/#/` and its
  person's id, and an emote's name is a `<span data-name>` link the same
  way, so both draw as before.
- **Replies** (`m.in_reply_to`) lead a run of their own, under a line
  naming what they answer: a hairline connector curving from the avatar
  below, the replied-to sender's 16px avatar, their name in `accent`
  Label, and one line of what they said in `ink-muted` Body Sm, cut with
  "…". The line reads a text's or notice's words with every whitespace
  run one space, a spoiler as its reason in brackets or `[spoiler]`
  (never its words), a mention as `@Name`; an emote as "* Name waves",
  an image as "image", anything else as "a message". A replied-to
  message the timeline doesn't hold is fetched once; meanwhile the line
  reads "Loading the message this replies to…", then "Replying to a
  deleted message", or "Couldn't load the message this replies to:"
  and the server's cause. A click on a line that shows the message (not
  a drag) scrolls it to the top of the list and tints it `accent-soft`
  for 1.5s, loading older pages until it shows or the room's start.
- **Replying**: while the pointer is on a message the server holds, a
  bar on `surface` with a hairline `border`, `radius-md` and `shadow-sm`
  sits over its top edge, `space-4` in from the right, holding a Sm
  ghost "Reply" icon button; a right-click opens the message's menu,
  "Reply" and, in Dev Mode, "View source". Starting a reply focuses the
  box, over which a bar reads "Replying to" and the author's name
  (semibold `ink`), with an "@ ON" / "@ OFF" switch (`accent` / `ink-muted`
  Label) and a "Cancel reply" close button; Escape in the box cancels
  too, once no mention suggestions show. "@ ON" mentions the author, so
  they're notified; the switch keeps its last setting for every room
  while Loaf runs, starting on, and a reply to the account's own message
  has none. The reply goes with `m.in_reply_to`; one the server can't
  give the replied-to message of isn't queued, and says so under the box.
  A reply being written stays with its room's draft, and comes back with
  its text when sending fails.
- **Jump to latest**: once more than the list's height of rows is below
  what it shows, a Secondary Sm button, "Jump to latest" with a down
  arrow and `shadow-md`, floats `space-3` over the list's bottom edge and
  `space-4` in from its right, rising 8px and fading in over
  `duration-base`. A click puts the list a screen above its end and
  glides it down the last screen over `duration-base` (`ease-out`), then
  follows new rows again; the wheel stops a glide where it is. Under
  reduced motion the click lands at the end at once.
- **Messages that mention you** (a message or emote your notification
  rules highlight: `m.mentions` naming you, your name in an older
  client's message, `@room`, your keywords) sit on `accent-soft` with a
  2px `accent` bar at the row's left edge, under the pointer too.
- **Emotes** (`m.emote`) stand on their own line: the sender's name then
  the action, "Mika waves", in Lora italic and `ink-muted`, with no avatar,
  name header or time, lined up with the message text. An action in Matrix
  HTML keeps its formatting inline in that line, as messages do, spoilers
  included.
- **Bridged people.** Someone a bridge brings in from Discord carries a
  small Discord mark in `ink-muted`: after their name on a run's first
  message, before the line of an emote. Resting the pointer on it reads
  "from Discord".
- **Images** (`m.image`) show in a box at their shape, at most 400×320
  and never grown, with the sender's blurred preview (blurhash) until the
  server's thumbnail arrives. A click shows the whole file over the window
  on a dimmed backdrop, its caption under it, until Escape or a click on
  the backdrop. A GIF plays, inline and full size, from its whole file,
  while its window is focused and visible; under reduced motion it holds
  still and plays only while the pointer is over it; a frame of 10 ms or
  less shows for 100 ms, as in browsers; one whose frames need more than
  256 MiB says it is too big. An image whose inline copy is already its whole file opens
  full size from that copy, without fetching it again. An image that doesn't load names the file
  and why.
- **GIFs from Loaf's GIF server** (`moe.loaf.gif`: `url` and `body` an
  https link, `info` its `w`, `h` and mimetype) show like an image's GIF,
  from the link, captioned with the body. Loaf fetches the link itself,
  only when its host is the reader's own server name or a subdomain of
  it (`loaf.moe`, `gifs.loaf.moe`); from any other host nothing is
  fetched and the row says which hosts Loaf loads GIFs from. The
  link-previews setting doesn't apply: the GIF is the message. One whose
  content has no https link shows as any other unknown event.
- **A message that is only one https link** always shows its link, and
  a preview under it when there is one. First Loaf asks the homeserver
  (`/preview_url`), which previews only the sites it allows; its preview
  is a card: the site's name, the page's title, two lines of its
  description, and its image, which a click shows full size. Data with
  neither a title nor an image is no preview. When the server has none,
  a link to a GIF site (tenor.com, giphy.com, klipy.com, and their
  subdomains) shows the GIF its page offers (`og:image`, else
  `twitter:image`), under the link and drawn like an image: it plays, and
  a click shows it full size. Its box comes at the size the page gives
  (`og:image:width`/`height`), or with the GIF when the page gives none.
  Loaf fetches a GIF site's page and image itself, over https from public
  addresses only, so a message can't make the reader's Loaf reach a device
  on their network. Any other link, and one whose preview fails, shows
  the link alone; failures are logged. A message from Discord through a
  bridge gets no preview from Loaf: Discord's own embed comes with it. A
  preview once found is kept for the session. A setting turns previews
  off; they are on until it is picked, and with them off the link shows
  alone and nothing is asked or fetched. The page's `og:video` is read for
  when Loaf plays video.
- **Everything else** shows as its JSON exactly as the server sent it, in
  `code` on a `danger-soft` block led by an alert icon, under the sender's
  avatar and name like any message, and in a run like any message. This
  covers files, stickers, polls, messages that can't be decrypted,
  membership and other state events, and event types loaf has never heard
  of.
- The avatar sits 1px down in its row, which leaves 3px of the row above
  and below it on a one-line message.
- **Hover** fills the row with `surface-hover` across the pane's width.
- **Selectable.** Names, text, emotes and JSON can be selected with the
  pointer and copied.

### Events that change another message

- An edit replaces its message's text in place. Nothing marks it as
  edited.
- A reaction has no row and is not drawn.
- A deletion has no row of its own, and the message it deletes loses its
  row: the rest of its run closes up. A message that was already deleted
  when it arrived has no row either.
- A poll response, a poll end, a live-location update and a call decline
  have no row. The SDK folds each into the poll, location share or call it
  belongs to, which shows as that event's raw JSON.

### Loading, empty and failed

- **A channel loading:** the header, with the loading loaf centred in the
  empty pane and no words.
- **Older messages loading:** a 32px loading loaf with "loading older
  messages" to its right in `caption` and `ink-muted`, the pair centred
  above the oldest message. Older messages are asked for when less
  than one pane height of messages is left above what the pane shows, so
  the notice is seen only by scrolling to the top before the page
  arrives.
- **The start of the room's history:** nothing. The oldest day label is
  the top of the list.
- **A room with no messages:** "No messages yet." in `body` and
  `ink-muted`, centred in the pane.
- **Messages that can't be loaded:** where the loaf was, an alert icon in
  `danger` and one sentence: "Couldn't load messages: can't reach
  loaf.moe." centred in the pane, or "Couldn't load older messages: can't
  reach loaf.moe." above the oldest message. There is no button. Core
  keeps trying and the line goes when it works. A refusal reads with the
  server's own code and text: "Couldn't load messages: loaf.moe answered
  M_FORBIDDEN: You are not in this room."

## Core

A new area beside `rooms`, reached from the account's rooms. Nothing in it
exposes an SDK type; one module holds every use of matrix-sdk-ui's
timeline, as `rooms/sdk.rs` does for the room list.

### The handle

`Rooms::timeline(&RoomId) -> Result<Option<Timeline>, Ended>`. Holding the
`Timeline` keeps the room's messages current; dropping it stops the work.
There is no timeline (`None`) for a room the account hasn't joined, and
the call answers `Err(Ended)` once the account has signed out, as the
other `Rooms` calls do. Signing out while a timeline is held ends its
list and its states. The shell opens no room for a row picked after the
account has signed out.

- `rows() -> LiveList<TimelineRow>`: the rows now and each batch of
  inserts, removes and sets.
- `states() -> TimelineStates`: the load state now and as it changes, in
  the shape of `SyncStates` (`get`, `next`).
- `load_older()`: asks for the next page of older events. It does nothing
  while a page is already loading or the start has been reached.

### Rows

```rust
pub enum TimelineRow {
    /// A local day that has messages, above its first one.
    Day(Date),
    /// A text, a notice, or an event shown as JSON.
    Message(Message),
    /// An action someone sent with `/me`.
    Emote(Emote),
}

pub struct Message {
    pub id: EventId,
    pub sender: Sender,
    pub sent: Timestamp,
    /// Whether it shows the avatar, name and time.
    pub place: RunPlace,          // Lead | Continued
    pub content: MessageContent,
}

pub enum MessageContent {
    Text(Text),        // m.text: its plain body, and its formatted text
    Notice(Notice),    // m.notice: its plain body, and its formatted text
    Image(Image),      // m.image: caption, size, blurhash, where its file is
    Unknown(Unknown),  // anything else: the event's JSON as sent
}

pub struct Emote {
    pub id: EventId,
    pub sender: Sender,
    pub sent: Timestamp,
    /// What follows the name: "waves".
    pub action: String,
    /// The action with its formatting, when it has any that shows.
    pub formatted: Option<Formatted>,
}

pub struct Sender {
    pub id: UserId,
    /// Their display name in this room, when they have one.
    pub name: Option<String>,
    /// The network a bridge brought them in from.
    pub network: Option<Network>,  // Discord
}
```

- `Text`, `Notice`, `Emote` and `Unknown` are the strong types: one per
  kind this slice draws, and one catch-all. A kind gets its own type in
  the slice that first draws it.
- `Unknown` holds the event's JSON as the server sent it, unparsed and
  unformatted.
- `Sender::network` comes from the room's bridges. Sync doesn't carry
  bridge state, so the core asks the server for the room's state when a
  timeline opens, and rows mark their senders once it answers; a failed
  ask is logged and marks no one. A bridge is an `m.bridge` or
  `uk.half-shot.bridge` event naming a bridge bot and protocol
  `discord`. Its bot is from that network, and so is anyone on the bot's
  server named with the bot's name up to its last `_` (OOYE's
  `_ooye_bot` brings in `_ooye_…`); a bot without `_` in its name brings
  in only itself.
- `Image` holds its caption (the body), its size in pixels when the sender
  gave one inside 1 to 32 768 a side (`PixelSize`), the sender's blurhash,
  and `ImageMedia`, which says where the file is and hides the SDK's
  types: on Matrix with its thumbnail (`MatrixImage`), or at a
  `moe.loaf.gif`'s https link (`GifLink`, which only an https URL
  builds). `Timeline::image(media, wanted)` fetches it on
  the core's runtime: `Preview` asks the server for a thumbnail at the
  size given, or for an encrypted file the sender's thumbnail, else the
  file, and for a GIF (by the sender's mimetype) the file, since its
  thumbnails are stills; `Full` is the file. `ImageMedia::preview_is_full`
  says when a preview is the whole file; a link's is always. A link is
  fetched through the `WebPages` port, after its host is checked against
  the account's server name. Failures are `MediaError`: couldn't reach,
  refused with the server's answer, undecryptable, the SDK's text, a
  link outside the server (`OutsideServer`, naming both), or the link's
  own fetch failure (`Web`, the `WebPageError`).
- `Date` is a day on the calendar, held as chrono's `NaiveDate` so every
  `Date` is a real day. It is built from a timestamp (`Date::local`),
  from the clock (`Date::today`) or from a `NaiveDate`, gives the day
  before it (`previous`), and converts into a `NaiveDate` to be
  formatted. `Timestamp` is milliseconds since the Unix epoch;
  `Timestamp::local` reads it in the device's time zone, and a moment
  the calendar can't hold reads as now. `EventId` is a Matrix event id.
- Rows are keyed for `LiveList`: a message or emote by its event id, a day
  by its date.
- `place` is worked out by core: `Lead` when the row above is a day, an
  emote, or a message from someone else; `Continued` otherwise.

### From the SDK's timeline

- The timeline is built live (`TimelineFocus::Live`), with threaded events
  shown in place as ordinary messages, with events the SDK fails to parse
  added (`add_failed_to_parse(true)`), and with an event filter that lets
  every event through. The SDK folds an edit, a reaction, a redaction of
  an existing event, poll responses, poll ends, live-location updates and
  call declines into their target whatever the filter answers: the filter
  only decides whether an event that would get an item gets one.
- Opening a timeline subscribes sync to the room
  (`RoomListService::set_room_subscriptions`), so its events arrive whole
  and with the member events that name their senders. The call sets the
  whole set of subscriptions: core keeps the five rooms opened last
  subscribed, and opening a sixth drops the one opened longest ago.
- Each batch of the SDK's diffs is applied to core's copy of the items,
  the rows are worked out from the whole copy, which the rows take their
  text from, and `reconcile` turns them into inserts, removes and sets,
  as the space rows do.
- An event item becomes `Text`, `Notice`, `Image` or `Emote` when it is
  an `m.room.message` of that type. A redacted item becomes no row: the SDK
  drops a message's JSON when it is deleted (`RemoteEventTimelineItem::
  redact`). Every other event item becomes `Unknown` with its
  `original_json`. A day whose every event is deleted has no row either.
- The SDK's date dividers become `Day` rows; core converts each to a local
  date with chrono, which the SDK already uses for the split. The read
  marker and the timeline-start item become no row.
- A sender's name is the profile's display name once the SDK has it.

### Load states

```rust
pub struct TimelineState {
    pub newest: Load,      // the first load of the room
    pub older: OlderLoad,  // pages before what is shown
}

pub enum Load { Loading, Loaded, Failed(LoadError) }
pub enum OlderLoad { More, Loading, Failed(LoadError), Start }
```

- `newest` is `Loading` from the moment the handle is made. It is `Loaded`
  once the timeline is built and either holds an event or has finished one
  page of back-pagination. Events the store already holds show at once,
  offline too. An event that sync brings while that first page is loading
  or failing makes the room `Loaded` with `older` at `More`, and the page
  is tried no further. A timeline that builds after failing to is
  `Loading` again until then.
- `older` is `More` until `load_older` runs, `Loading` while a page is in
  flight, `Start` once the room's first event has been reached.
- `Start` returns to `More` when the SDK's pagination status goes idle
  short of the room's first event. A sync that skipped events (`limited`,
  after the client was away for more than a sync holds) makes the SDK
  keep only the newest events, so the ones before them load again.
  A page that reached the start reads the status once its wait for rows
  is over, and is `More` when such a sync arrived during the wait.
- A page's rows are published before `older` returns to `More` or
  reaches `Start`, so a caller that asks for the next page when it sees
  `More` has the page in hand, and one that sees `Start` with no rows
  has an empty room. The SDK answers a page before its timeline holds it
  and gives no signal for that, so core waits until the rows show the page,
  or 2 s for a page that brings none. The SDK holds back all but the
  newest events of a room and shows them before it asks the server, so an
  older first row alone doesn't mean the page: a page from the server
  moves the oldest event the SDK's timeline holds, and is shown once the
  rows start at that event. A page made only of held-back events leaves
  that event where it is, and is shown once the first row changes.
- A failure sets `Failed` and core tries again with `retry.rs`'s backoff
  for as long as the handle is held. The state stays `Failed` between
  tries and changes when a try works.

### Errors

```rust
pub enum LoadError {
    /// The server gave no Matrix answer.
    CouldntReach(Unreachable),
    /// The server's answer, kept whole.
    Refused(Refusal),
    /// matrix-sdk failed on this device; `message` is its own text.
    Sdk { message: String },
}
```

Built by `From` impls on the SDK's timeline and pagination errors, in the
SDK module.

## Desktop

### Components (`ui/`)

- **`message`**: the Message component from the design system. It draws a
  lead message, a continued message, an emote line, a day label, and the
  raw-JSON block, each from plain inputs (person id and name, the time as
  text, the words). Text parts are `SelectableText`. The row hover lives
  here.
- **`message_list`**: the scrolling list, built on gpui-component's
  `MessageScroller` and `MessageScrollerState` with the jump button off.
  It takes rows as inserts, removes and sets, opens at the end, follows
  the end, keeps its place when rows arrive above, and reports when it
  is near its top. The slot over the first row, for the loading loaf or
  the error line, is always the scroller's first row and is empty when
  nothing shows there. The list is near its top when less than its own
  height of rows is above its viewport, worked out after each frame from
  the scroller's position and the heights its rows were drawn at; a row
  not drawn yet counts as the mean of the ones that were. Rows that
  arrive leave the list not near its top until a frame has drawn them.
  A row that
  arrives right under the top of a list scrolled there, as an older page
  does, leaves the row it moved down at the top of the viewport, so a loaded
  page is read by scrolling up; a row that arrives further down leaves
  the list where it is. When what the slot shows
  changes, the pane has the list measure it afresh, and a list at its
  very top scrolls it into view.
- **`loading_loaf`**: the design system's loading loaf at the two sizes
  the wires use, following `motion.md`, reduced motion included. GPUI
  clips only to rectangles, so the rising circle is painted as rows one
  device pixel tall.
- **`pane_header`**: the 52px header: a lead (`icon-md` in `ink-muted`,
  or a 24px avatar), the name in `title-md`, and the hairline under it.
- **`surface`** mounts gpui-base's `TextSelectionLayer`, which selection
  needs. What is selectable is what draws as `SelectableText`: message
  text, sender names, emote lines and error text (banners, field errors,
  load failures).
- `LoadNotice` has four forms: `loading` and `failed` centred in the
  pane, `loading_older` and `failed_older` above the oldest message.

### The pane (`features/shell/`)

- The shell observes the column's selection. A selected row opens that
  room's `Timeline` through the bridge; clearing the selection drops it.
  A row's key names its room through the lists the column was built
  from, since a channel's key also carries its category.
- One bridge entity, `ObservedTimeline`, holds the `Timeline`, its rows and
  its `TimelineState`, and emits each batch of row changes as a
  `TimelineChange`, so the list can splice; rows that arrive one under
  the other, as a page's do, are one insert. It holds each row as the
  type the view names, converted from core's row once, as the row
  arrives or changes: the pane's `ShownRow` carries the id, name, time
  and body as shared strings, so drawing a row copies no text. It makes
  each change to the rows it holds, in place. Observers are notified of
  each new load state. One task takes both rows and states, rows first
  when both wait, so a page's rows reach the pane before the state that
  follows them. Core re-exports eyeball-im's `VectorDiff`, the
  type `LiveList::next` already returns, so the bridge can name it.
- The header shows the name and lead the room's row has now: the shell
  hands them to the open pane each time the column's rows change.
- The pane draws the header, then by state: the centred loaf (`newest` is
  `Loading` with no rows), the centred error line (`Failed` with no
  rows), "No messages yet." (`Loaded`, no rows, `older` is `Start`), or
  the list. Above the list's first row: the small loaf and its label
  while `older` is `Loading`, the error line while it is `Failed`.
- When the list is near its top the pane calls `load_older`, which
  does nothing unless `older` is `More`. A list shorter than the pane is always near its top, so
  pages load until the pane is full or the room's start is held.
- A room that is loaded with no row to show but more to load (every held
  event folds into another message) shows the centred loaf and loads the
  next page.
- A sender with no display name shows their user id's local part, as the
  profile card does.

### Words (`messages.rs`)

- `NO_MESSAGES_YET`, `LOADING_OLDER_MESSAGES`.
- `clock_time`: a timestamp as "9:12 AM" in the local zone.
- `near_day_label`: "Today" or "Yesterday" for a date that is one of
  them, given today's date. `written_date`: a date as "Dec 10, 2026".
- `emote`: a name and an action as "Mika waves".
- `couldnt_load_messages` and `couldnt_load_older_messages`: a server name
  and a `LoadError` as one sentence.

Desktop takes chrono as a direct dependency to format the clock time and
the written date. It is already in the build through matrix-sdk-ui.

## Tests

Core, against the mock server the room-list tests use:

- Text, notice, image and emote events become their rows; a file, a state
  event and a custom event type each become `Unknown` holding the JSON
  sent.
- A run: three messages from one person are `Lead`, `Continued`,
  `Continued`; another sender, a new day, and an emote each start a new
  `Lead` after them.
- An edit changes its message's row with one set; a reaction adds no row;
  deleting a message removes its row, and the message after it becomes
  the `Lead` when the deleted one led the run.
- `load_older` puts older rows above the ones held, as inserts, and
  `older` reaches `Start` at the room's first event.
- After `Start`, a sync that skipped events sets `older` to `More`, and
  so does one that arrives while the page that reached the start waits
  for its rows.
- A page's rows are held by the time `older` is `More` again, and a
  second `load_older` while one runs sends one request.
- A failed page sets `Failed` with the typed error, and a later try that
  works clears it.
- Opening a room asks sync for it, and sync keeps the five rooms opened
  last.
- A room that isn't joined has no timeline.
- A timeline that can't open reports why, then loads once it can; an
  empty room is `Loading` again once it opens.
- An event from sync loads a room whose first page keeps failing.
- A room whose one page reaches the start holds its rows once it is
  `Loaded`.
- Dropping the handle ends the list, and so does signing out.

Day tests place events more than a day apart so they hold in any zone.

Desktop:

- `near_day_label` picks today, yesterday or neither; `clock_time`
  renders morning, noon and midnight on the 12-hour clock.
- A batch of row changes is made to the held rows in order, and rows
  arriving one under the other are one insert.
- Selecting a row shows its messages; clearing the selection shows the
  prompt again.
- The pane shows the loaf, the error line, the empty line or the list for
  each state, the error line also for an older page that fails under no
  row; an event with no row of its own shows its JSON under its day.
- The list stays at its end as a row arrives, and keeps its place as rows
  arrive above; at its top it stays put as a row arrives further down.
- Nearing the top asks for older messages, before the first message
  scrolls into the pane.
- A room whose timeline can't open shows why, then its messages once it
  can.

No test checks a label or a fixed sentence against its own text.

## Order

Core first, then the `ui/` components, then the pane, on one branch based
on `feat/messages-module`. Whether that goes up as one PR or two is
Chris's call when it is ready.

## Left to the builder

- The exact Rust names and module layout, within the shapes above and
  `docs/rust-style.md`.
- How many events a page asks for.
- How the selected row's key leads to its room id. A person's row is keyed
  by user id today; the builder carries the room id where it is needed.
- How the emote's type (Lora italic, weight 500, 15px on 22px) is set in
  `ui/`, given the type styles come from the design tokens.
- Whether `SelectableText` selection can run across rows. Within one row
  is enough.
- Confirming from the SDK's source that every remote event item that is
  not redacted carries `original_json`, and saying so before building if
  one kind does not.
- Pixel values not fixed by the wires or the Message spec.

## Calls made while writing this

Marked so Chris can overrule them:

- Poll responses, poll ends, live-location updates and call declines
  have no row, since the SDK's timeline gives them none.
- A message in a thread shows in the channel in its place, since threads
  are not drawn.
- An edited message shows no "edited" mark.
- The day label does not change at midnight while a channel stays open; it
  is right the next time the pane draws.
- Time and date are English and 12-hour whatever the system's locale.
- A sender with no display name shows their user id's local part.
- The failure line names the server by the name the can't-reach banner
  uses. Both show at once when the server can't be reached.
- The words "No messages yet." and "Couldn't load messages: …" are the
  ones drawn on the wires; Chris picked the states, the exact wording is
  proposed.
- An emote has the same gap above it as a new person's message, and shows
  no time.
- The scrollbar is gpui-component's, as the channel column's is.
