# Joining a voice channel's call

Date: 2026-12-23
Status: approved by Chris 2026-12-23
Plan: [voice join](../plans/2026-12-23-voice-join.md)
Wires: the "voice-channels" page of the Loaf Chat wires canvas
(https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf), version
1798079699-3889, approved by Chris 2026-12-23: CallJoining, CallJoined,
CallEncrypted, CallReconnecting, CallError and CallText, each light and dark
Component specs: CallSection, IconButton (danger variant) and Banner (timed
banner) in the Loaf design system
(https://claude.ai/artifact/VLqWvdRRxLSKTmU7Gy7Bkx), version
1798079677-902e
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10632852828
Builds on: [voice channels, displayed](2026-12-22-voice-channels-display-design.md)

## Why

A voice channel shows who is in its call and nothing can be joined. This
slice lets a person join a voice channel's call, hear the others, and leave.

## Goals

- Clicking a joined voice channel joins its call and plays the other
  people's audio.
- A call section by the profile card shows the call the account is in, from
  anywhere in the app, with the control that leaves it.
- A dropped connection reconnects by itself; a failure that can't be retried
  ends the call and says what failed.
- `loaf-core` joins and leaves a call and reports its state through a typed
  API, with every Matrix rule of a call inside it.

## Non-goals

- Sending the microphone, mute, video, screen share, device pickers,
  speaking indicators, per-person volume.
- Calls in text channels and direct messages.
- The spec-form membership (`m.rtc.member` sticky events, MSC4354) and the
  homeserver token endpoint of MSC4195 (`/rtc/livekit/get_token`).
- Media keys sent as room events (the older transport).
- A call backend other than LiveKit.
- Ringing, notifications, call history, how long a call has run.
- The iOS app, Windows.

## Anti-goals

- A person shown in a call their app has left or crashed out of, where the
  homeserver gives a way to prevent it.
- A control that can't do what it says: leave always leaves, joining can
  always be abandoned.
- A retry loop, timeout or queue of ours over one the SDKs already run.
- An app-wide audio setting changed to make the call play.
- A LiveKit or matrix-sdk type in core's public API.
- libwebrtc linked into `loaf-core`.

## Constraints

- `CLAUDE.md`'s design rules, `docs/rust-style.md`, the workspace lints
  (`unsafe` forbidden).
- matrix-sdk and matrix-sdk-ui stay at 0.19.1, with no new feature flags.
- New dependency, approved by Chris 2026-12-23: `livekit` =0.15.0
  (Apache-2.0), in `loaf-desktop` only. Its build downloads LiveKit's
  prebuilt libwebrtc and compiles a C++ bridge. Measured on macOS arm64:
  about 90 s once per clean build directory, 887 MB of build output, the
  debug app 165.0 MB to 186.7 MB, 48 crates added to the lockfile.
- With it, in `loaf-desktop` only: `livekit-signaling` =0.4.3, the crate
  `livekit` 0.15.0 itself links, named for its error type `SignalError`,
  which `livekit` returns and doesn't re-export; and `http` 1.5 for the
  tests alone, which build LiveKit's errors with its status codes.
- Also in `loaf-desktop`: `rustls` 0.23 with `aws_lc_rs`, already in the
  build, named so the adapter can make AWS-LC rustls's backend before
  LiveKit connects. The build holds both of rustls's backends (AWS-LC and
  ring), and rustls panics when asked to pick between them, which is what
  LiveKit's websocket does. `tracing-subscriber` gains `tracing-log`, so
  LiveKit's and libwebrtc's log lines land in the app's log. Kept out of
  it whatever `RUST_LOG` asks for: LiveKit's engine (`livekit::rtc_engine`)
  at every level, whose lines hold the call token, TURN credentials and ICE
  passwords; its room (`livekit::room`) below info, whose debug line is the
  sync state of a resumed call with the ICE passwords; `tungstenite` below
  info, whose trace line is the handshake request with the call token;
  `libwebrtc` below error, which warns about every frame whose key doesn't
  fit.
- The foot (toasts, call section, profile card) takes the clicks made on
  it: the lists scroll behind it, and a click on leave reaches no row
  there. The wheel over the foot still scrolls them.
- macOS and Linux both. The Linux paths can't be built on the Mac this is
  written on: CI's build checks them and Chris checks the audio.
- Only what the wires show is built.

## What joining a call takes

Read from the MSCs, Element Call 0.30.2, matrix-js-sdk, lk-jwt-service and
the dependency sources; the full findings are in `voice-join-findings.md` in
the shared notes folder.

1. **The backend.** A LiveKit SFU and its token service
   (`livekit_service_url`). The homeserver advertises its own (MSC4143's
   `/rtc/transports`, or `.well-known` `org.matrix.msc4143.rtc_foci`), and
   each membership in a call lists its sender's (`foci_preferred`). A
   listener connects to the backend of every person it hears.
2. **The token.** An OpenID token from the homeserver, posted to
   `{livekit_service_url}/sfu/get` as `{room, openid_token, device_id}`;
   the answer is `{url, jwt}`. The LiveKit identity is
   `{user_id}:{device_id}`.
3. **The membership.** State event `org.matrix.msc3401.call.member`, state
   key `_{user_id}_{device_id}_m.call`, content `application: "m.call"`,
   `call_id: ""`, `scope: "m.room"`, `device_id`, `expires` (4 h),
   `focus_active`, `foci_preferred`. Leaving is the same event, empty.
4. **The delayed leave (MSC4140).** The empty membership is also scheduled
   as a delayed event, 8 s ahead, and its delay restarted every 5 s. An app
   that dies stops restarting it and leaves the call within 8 s.
5. **Media keys.** In an encrypted room each sender encrypts its frames
   with its own key and sends that key, Olm-encrypted, to every device with
   a membership in the call: to-device event
   `io.element.call.encryption_keys`, content `{room_id, member:
   {claimed_device_id}, keys: {index, key}}`. LiveKit's frame encryption
   takes it as that sender's key (HKDF, key ring of 256, ratchet window 10,
   as Element Call sets it). A room that isn't encrypted has an unencrypted
   call.

### What is already there

- matrix-sdk 0.19.1: `Client::discover_rtc_transports` (endpoint, cached,
  well-known fallback); `Account::request_openid_token`;
  `Room::send_state_event_for_key`; ruma's `CallMemberEventContent`,
  `CallMemberStateKey`, and request types for delayed events (send,
  restart, cancel) sent with `Client::send`; to-device events delivered,
  decrypted, to `Client::add_event_handler` as `Raw<AnyToDeviceEvent>`; a
  room's memberships in the store (the display slice reads them).
- `livekit` 0.15.0: connecting and subscribing; three tries of a first
  connect; reconnecting a dropped call (up to 10 attempts over about 60 s,
  reported as reconnecting, then reconnected or disconnected with a
  reason); frame encryption with per-sender keys (`KeyProvider::set_key`);
  playing remote audio through WebRTC's own audio device module
  (`PlatformAudio`: CoreAudio, PulseAudio/ALSA), an output stream of its
  own. Since 2027-01-01 Loaf plays the call itself and `PlatformAudio`
  is not created: see
  [a call's audio, captured and played by Loaf](2027-01-01-call-audio-design.md).
- No dependency joins a MatrixRTC call. Ours is the gap: the membership and
  its delayed leave, the token exchange, handing keys to LiveKit, and the
  call's state.

## Approaches

Where the LiveKit code lives; core owns everything Matrix in each.

1. **A port in core, the adapter in desktop (picked).** Core defines a
   `MediaEngine` port, as it does `SecretStore` and `AuthBrowser`, with a
   fake. `loaf-desktop` implements it with `livekit` under `platform/`.
   Core links no libwebrtc and its tests run every failure path against the
   fake. The iOS app can implement the port with LiveKit's Swift SDK.
2. **LiveKit inside core.** One place, and iOS reuses it through the
   crate's iOS prebuilt. Core then compiles the C++ bridge, needs a seam
   for tests anyway, and iOS audio goes through WebRTC's generic device
   module.
3. **A `loaf-calls` crate for the adapter.** Approach 1 with a crate that
   pays off only when a second app uses it.

Chris picked 1.

## What the user sees

Decided by Chris. The look is the wires'.

- **Opening a joined voice channel's row** selects it, shows the voice
  pane with the people in its call at once (as today), and starts joining.
  There is no join button.
- **Opening a row is one action with two triggers:** a click, or Enter on
  the highlighted row. The arrow keys move a highlight through the column,
  as hovering does, and open nothing. This corrects the channel column for
  every kind of row: today the arrow keys move the selection and the
  selected room opens. A voice row has no rule of its own.
- **The call section** sits with the profile card at the bottom of the
  channel column from the moment a join starts until the call ends,
  whatever channel or space is open. It shows the voice channel's name and
  the call's controls.
- **Joining:** the call section shows a loading indicator until connected.
- **Leave** is in the call section and is this slice's only control. While
  joining it abandons the join.
- **Encrypted call:** a lock icon in the call section.
- **Opening another channel** leaves nothing. Clicking the voice channel of
  the call the account is in only opens its pane. Clicking another voice
  channel leaves the first call and joins the second.
- **Connection lost:** the call section stays and a general message says
  the connection was lost and is reconnecting; it clears when the call is
  back.
- **One person's backend fails** (their token service refuses, or it
  can't be reached after its retries) while the rest of the call works:
  the call goes on without that person's audio, and the error naming
  their server shows as the red 5-second error.
- **Permanent error:** the call ends, the call section goes, and the error
  shows in red where errors show today (the banner slot above the profile
  card) for 5 seconds, then disappears. Nothing retries.
- The person is in the People grid and under the voice row like everyone
  else, unmarked.
- Quitting the app while in a call leaves the call.

### As the wires draw it

Chris's picks on the boards, reported by the design system session:

- **Call section:** one card with the profile card, in two parts: the call
  row on top, a hairline `border` rule, then the profile content
  unchanged. Row padding `space-2`, `space-3` on the left, `space-2` gaps.
- **Call row:** `volume-2` at `icon-sm` in `ink`; the channel's name in
  `title-sm` / `ink`, one line, ending in an ellipsis; for an encrypted
  call a `lock` at `icon-sm` in `ink-muted`, 6px after the name; the leave
  control at the end.
- **Leave:** the danger IconButton at `control-sm` with Lucide
  `phone-off`, label and tooltip "leave call".
- **Joining:** a 20px loading loaf where the speaker icon is, the name in
  `ink-muted`, "joining" under it in `caption` / `ink-muted`. The person
  is not among the people yet.
- **Connection lost:** the call section as when joined, and a Warning
  Banner in the banner slot above the card: title "lost connection", body
  "Reconnecting." It leaves when the call is back.
- **A join that failed:** the call section goes; the Danger Banner in the
  banner slot, title "couldn't join <channel>", body the app's one
  sentence, for 5 seconds with no dismiss button. It fades in rising
  `space-2` over `duration-rise` on `ease-rise` and fades out over
  `duration-base` on `ease-in`.
- The channel list's bottom padding grows by the call section's height.
- The voice row of the call the account is in looks like any other.
- **Titles the boards don't draw, decided by Chris 2026-12-23:** "call
  ended" when an error ends a call that was running (removed, closed,
  reconnecting gave up, membership refused), and "can't hear everyone"
  when one person's backend fails and the call goes on.

### Toasts

Decided by Chris 2026-12-23. The banner slot above the profile card holds
toasts: the design system's existing Banner cards, several at once, with
nothing new in the design system.

- A toast is permanent or timed. A permanent one stays until its cause
  clears: "can't reach loaf.example" until sync is back, "lost connection"
  until the call is. A timed one goes after 5 seconds: a call that ended
  with an error, and each error that joins a call's `unheard`.
- Each error is its own toast with its own 5 seconds; none replaces
  another.
- The newest toast sits on top, nearest the channel list. (This doc's
  call.)
- A toast arrives and fades out as every Banner does, "can't reach"
  included.

## Core

### The API

`Rooms` hands out the account's calls:

```rust
impl Rooms {
    /// The account's call: the one it is in, and joining and leaving.
    /// `Err(Ended)` once the account has been signed out.
    pub fn calls(&self) -> Result<Calls, Ended>;
}

impl Calls {
    /// Leaves any call the account is in, then joins `room`'s. What
    /// happens next is reported by `status`.
    pub fn join(&self, room: &RoomId);
    /// Leaves the call the account is in or is joining. Resolves once the
    /// homeserver has the leave or has refused it.
    pub fn leave(&self) -> impl Future<Output = ()> + Send;
    /// The call's status now and as it changes. `Err(Ended)` once the
    /// account has been signed out.
    pub fn status(&self) -> Result<CallStatuses, Ended>;
}

pub enum CallStatus {
    /// The account is in no call.
    None,
    /// The account is joining or in a call.
    Active(Call),
    /// The last call ended by itself: why, and how far the account had
    /// come into it.
    Ended { room: RoomId, error: CallError, during: CallStage },
}

pub enum CallStage { Joining, Joined }

pub struct Call {
    pub room: RoomId,
    /// How the call's media is encrypted: per sender when the room is.
    pub encryption: MediaEncryption,
    pub connection: CallConnection,
    /// Why people in the call aren't heard: an error for each backend that
    /// can't be connected now, and one for each membership that names no
    /// backend that reads. A backend being connected to for people it hasn't
    /// failed for isn't here until that fails.
    pub unheard: Vec<CallError>,
}

pub enum CallConnection { Joining, Connected, Reconnecting }
```

- One call per account at a time; `join` while in another is a switch, and
  that rule is core's.
- `join` for the room of the active call changes nothing.
- `join` for a room that isn't a voice channel the account has joined
  reports `Ended` with `CallError::NotAVoiceChannel`. A call whose room the
  account leaves reports `Ended` with `CallError::LeftRoom`.
- `Ended` stays the status until the next `join`; how long the app shows it
  is the app's.
- The channel's name comes from the `Channel` the app already holds: the
  shell keeps the name of each voice channel it joined, taking a new one
  whenever an open list has it, so the call section names the call from
  anywhere in the app.
- `Ended` says whether the call had been joined (`Joined`: it had been
  connected, whether or not it was reconnecting) or was still being joined
  (`Joining`). `CallStatuses` skips a status replaced before it was read, so
  an app can't tell from the statuses it saw. The shell titles the error
  from it: "call ended", or "couldn't join <channel>".
- After sign-out the statuses already handed out end, as the lists do;
  `calls` and `status` return `Err(Ended)`, and `join` and `leave` do nothing.

### Errors

`CallError` has a variant per outcome the app words differently, each
holding the real terms; SDK and port errors convert with `From`:

| Variant | When | Retried first |
|---|---|---|
| `NoBackend { server }` | the homeserver advertises no LiveKit transport | no |
| `InvalidBackend { server, url }` | the homeserver advertises LiveKit transports, and the URL of none reads; `url` is the first one's | no |
| `TokenRefused { service, code, text }` | the token service answers with a 4xx or a Matrix error; `text` is the Matrix error's, or the first 200 characters of a plain text body, or the status's reason | no |
| `TokenUnreadable { service }` | the token service answers with a success that holds no token | no |
| `MembershipRefused { server, code, text }` | the homeserver refuses the member event (a 4xx but 429), at join or during the call | no |
| `Removed { host }` | the backend removed this device | no |
| `CallClosed { host }` | the backend closed the call's room | no |
| `JoinedElsewhere { host }` | this device joined the call on the backend a second time, and the backend keeps the newer connection | no |
| `HomeserverUnreachable { server }` | a request of the join can't reach the homeserver, or gets a 5xx that isn't Matrix's | by matrix-sdk's short retry, 3 tries; the encryption lookup as step 2 below says |
| `TokenServiceUnreachable { service }` | `/sfu/get` can't be reached, or answers 5xx with no Matrix error | see below |
| `BackendUnreachable { host }` | LiveKit gave up connecting or reconnecting | by LiveKit, 3 tries / about 60 s |
| `BackendFailed { host, text }` | LiveKit reports anything else about the backend, in its own words | no |
| `HomeserverFailed { server, code, text }` | the homeserver answers a request of the join with any other error | no |
| `PersonWithoutBackend { user }` | only in `unheard`: someone's membership names no LiveKit backend | no |
| `PersonWithInvalidBackend { user, url }` | only in `unheard`: the URL of the backend someone's membership names doesn't read | no |
| `NoAudioOutput { text }` | this machine has no audio output, or it can't be opened | no |
| `NotAVoiceChannel` | `join` on anything else | no |
| `LeftRoom` | the account is no longer in the call's room, while joining or during the call | no |
| `Sdk { text }` | matrix-sdk fails on this device, as when its store can't be read | no |

`/sfu/get` is our one request no SDK retries. It goes through the HTTP
client matrix-sdk holds and is tried again with core's `next_retry` waits
(1 s, 2 s, 4 s …) for at most 60 s from the first try, matching LiveKit's
own limit: it is given up on as soon as the next try would come after that
(at 31 s when every try fails at once), or at 60 s when a try is still
waiting for its answer. Then it is `TokenServiceUnreachable`. A 5xx with no
Matrix error in its body is a proxy answering for a service that is down,
and is tried again as no answer is. A 4xx, or any answer with a Matrix
`errcode`, is `TokenRefused` at once. (A call of this
doc: Chris asked for "can't reach" to be retried and for no machinery; this
is the smallest retry that does the first.)

### Joining, step by step

1. Status becomes `Active { Joining }`, encrypted as far as the store knows.
2. Discover the homeserver's transports; none that is LiveKit ends with
   `NoBackend`. Ask the homeserver whether the room is encrypted when the
   store doesn't know (sliding sync leaves it open for a room with no
   encryption event). matrix-sdk sends the transports request with its
   short retry. Its encryption lookup takes no request config and follows
   the client's: one try on a client that signed in this run, and on a
   restored one 5xx and 429 are tried again for up to 15 minutes and a
   network failure isn't.
3. Read the room's active memberships from the store. The backends to
   connect to are the distinct first `foci_preferred` of every other
   member, plus the homeserver's own when nobody else is in the call. (This
   also covers older clients that all use the oldest member's backend.)
4. For each backend: OpenID token, `/sfu/get`, then `MediaEngine::connect`.
   The OpenID, delayed leave and membership requests are each sent with
   matrix-sdk's short retry (`RequestConfig::short_retry`).
5. Once one backend is connected, schedule the delayed leave, then send the membership, with the
   homeserver's own transport as `foci_preferred`, its URL spelled as
   advertised. In this order a homeserver that knows nothing of MSC4140 and
   takes the delayed leave for one to send now has it replaced by the
   membership.
   - A homeserver that refuses the delayed leave (any 4xx but 429, with or
     without an error code), or accepts the request and names no delayed
     event, has no delayed events: that is logged and the membership sent
     alone. The call is joined, and a crash shows the person in it until
     the membership's expiry (decided by Chris for a homeserver without
     MSC4140).
   - A delayed leave that gets no usable answer (the homeserver can't be
     reached, or still answers 5xx or 429 on the last try) ends the join
     with `HomeserverUnreachable`, or `HomeserverFailed`.
   - When this account's last call in the same room is still being left,
     this step waits for that to finish, and when that call's delayed leave
     wasn't cancelled, until it has been sent (8 s after it was last
     scheduled), so the old leave can't undo the new membership. Joining
     another room, leaving and quitting don't wait for it.
6. Status becomes `Active { Connected }` once one backend is connected and
   the membership is sent (decided by Chris). The backends still being
   connected to go on in the background: the people on each are heard when
   it connects.

Leaving mid-join stops at whichever step is running, disconnects what
connected, and sends the empty membership if the membership was sent. The
one step that is finished is scheduling the delayed leave, so that its id
is known and it can be cancelled; the connections are dropped at once, while
its answer is still awaited.

### While in the call

- **Delayed leave:** restarted every 5 s. A restart answered "not found"
  means the homeserver already sent the leave: the membership and a new
  delayed leave are sent again.
- **Expiry:** the membership is sent again 10 minutes before its 4 h run
  out, as an extension: `created_ts` says when the device joined and
  `expires` counts one more 4 h from there. A homeserver takes a state
  event equal to the one it has for no change, so sending the same content
  would extend nothing; `created_ts` also keeps the person's place in the
  order people joined.
- **A restart, extension or repeated membership that fails** (after
  matrix-sdk's short retry) is logged, and what failed is sent again at the
  next 5 s restart.
- **A membership the homeserver refuses** while it is sent again or
  extended, as when the account was kicked from the room, ends the call
  with `MembershipRefused` (decided by Chris). A refusal is any 4xx
  but 429, here as at join: a 429 or a 5xx is a failure like any other, and
  the call goes on.
- **The account is no longer in the room:** when sync shows it was kicked
  or banned, or left from another device, the call ends with `LeftRoom`,
  which the app words "You're no longer in <channel>." (provisional: Chris
  confirms the sentence). The homeserver may refuse the leave requests that
  follow; that is logged.
- **People coming and going:** a member whose backend has no connection
  yet gets one (token, connect); a connection nobody is on any more is
  dropped. The memberships are read again when sync brings a call member
  event or a redaction in the room, or more updates than were kept;
  messages, receipts and other state leave them as they are.
- **Keys:** a to-device `io.element.call.encryption_keys` for the call's
  room, from a device with a membership in it, is handed to the engine for
  identity `{sender}:{claimed_device_id}`, on every connection: an older
  client sends its media to the oldest member's backend, not its own. A key
  that arrives before its sender's connection exists is kept and handed
  over when it does. So is one from a device not in the call, when its
  sender is a joined member of the room (the homeserver is asked when the
  store doesn't have every member): to-device events and memberships come
  on two sync connections, so the key of someone who just joined can arrive
  before their membership. It reaches the engine only once they are in the
  call. When the members can't be read, that key is dropped (logged) and
  those already kept stay. Keys stay until the call ends, also when their device leaves it: one
  whose delayed leave fired sends its membership again, and may not send its
  key again. Keys for other rooms, from people not in the room, and in the
  clear to an encrypted call are dropped (logged). This device sends no key:
  it publishes nothing.
- **One backend of several failing:** at join or when a person arrives,
  a backend that refuses or can't be reached is added to the call's
  `unheard` and the call goes on with the rest; it is tried again only
  when the people on it change, and leaves `unheard` when it connects or
  nobody it failed for is on it any more: while it is tried again for people
  who came after the failure alone, nothing is reported until that try gives
  up. A backend still being connected to for the first
  time isn't in `unheard`; its error is added when it gives up, which may
  be after the call is `Connected`. The call ends only when no backend at all
  could be connected at join (with the error of the one whose people
  joined first), or when a connection that was up ends.
- **Someone on no backend that reads:** a person whose membership names no
  LiveKit backend, or one whose URL doesn't read, can't be heard. The call
  goes on without them and their error is in `unheard` for as long as they
  are in the call.
- **Reconnecting:** when any connection reports reconnecting the status is
  `Reconnecting`; `Connected` again when all are back. A connection that
  gives up ends the call with `BackendUnreachable`; `Removed`,
  `CallClosed` and `JoinedElsewhere` come from the disconnect reason.
- **Ending by itself:** every connection starts to close and the status
  becomes `Ended` at once; the empty membership is sent and the delayed
  leave cancelled while the connections close.

### Leaving

Report status `None` and start disconnecting at once, which stops the
audio, and meanwhile send the empty membership and, once the homeserver has
taken it, cancel the delayed leave; `leave()` resolves when those two
requests have answered, for this call and any left just before it. Closing
a LiveKit room can take LiveKit any length of time (10 s or more while its
connection is being resumed), so nothing waits for it: not the homeserver
requests, `leave()`, quitting, signing out, joining the room again, nor the
report of an error on one connection while others close. The app going to
the background (quitting) and signing out leave the call the same way. The requests are sent with
matrix-sdk's own short retry (`RequestConfig::short_retry`), so quitting
waits no longer than the SDK gives up in. If the homeserver can't be
reached the delayed leave fires by itself within 8 s (with MSC4140);
without MSC4140 the person shows in the call until the membership's expiry.

A switch disconnects the first call and starts joining the second without
waiting for the first call's leave requests: they are two rooms.

### The port

```rust
/// Carries a call's media: connects to a call backend and plays what the
/// people on it send.
#[async_trait]
pub trait MediaEngine: Send + Sync {
    /// Connects to the backend at `url` with `token`, subscribes to
    /// everyone's audio and plays it, decrypting it as `encryption` says.
    async fn connect(&self, url: &str, token: &str, encryption: MediaEncryption)
        -> Result<Box<dyn MediaConnection>, MediaError>;
}

#[async_trait]
pub trait MediaConnection: Send + Sync {
    /// The key `identity` encrypts its frames with, at `index`.
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>);
    /// What happens to the connection next; `None` once it has ended.
    async fn next_event(&mut self) -> Option<MediaEvent>;
    async fn disconnect(self: Box<Self>);
}

pub enum MediaEvent { Reconnecting, Reconnected, Ended(MediaEnd) }
/// Not encrypted, or each sender's frames with that sender's own key.
pub enum MediaEncryption { None, PerSender }
pub enum MediaEnd { Unreachable, Removed, Closed, JoinedElsewhere, Other { message: String } }
```

`Platform` gains `media: Arc<dyn MediaEngine>`. `fakes.rs` gains a scripted
`FakeMediaEngine` (refuse a connect, emit events, record keys and
disconnects) behind `test-support`.

### Where it lives

A `calls` module in `loaf-core` beside `rooms` (`calls.rs`, `calls/`): the
API and errors, the membership, the token exchange, the key ring, a link to
each backend, the requests to matrix-sdk's client and rooms (`calls/sdk.rs`),
and one task per active call that owns its connections and timers and ends
with the call or the session.

## Desktop

- `platform/`: `LiveKitEngine`, the `MediaEngine` over `livekit`. It
  opens the call's audio (`loaf-codecs`' `CallAudio`, which took
  `PlatformAudio`'s place on 2027-01-01) before the first connection is dialled
  and closes it as the last starts to disconnect; ends the connect with
  `NoAudioOutput`, nothing dialled, when that fails or lists no output
  device; takes a room LiveKit has already closed as closed; maps
  `RoomEvent::Reconnecting`, `Reconnected` and `Disconnected { reason }`,
  whatever the reason, to `MediaEvent`, with `DuplicateIdentity` as
  `JoinedElsewhere`; logs LiveKit's own error or reason; builds the
  `KeyProvider` with Element Call's settings. Nothing else in the app names `livekit`.
- `features/shell/`: the call section in the foot, drawn from the call's
  status and the channel's name; the toasts (`features/shell/toasts.rs`):
  the list of toasts on show, each permanent or timed, with a timed one's
  5 s countdown, drawn as Banners in the foot; what a status change says
  in toasts (`features/shell/call_toasts.rs`); the "can't reach" warning
  the foot draws today becomes a permanent toast; opening a voice row
  calls `join`, also when that row is open already, so a call that ended
  or was left is joined again from its row (core changes nothing when the
  account is in it).
- `ui/row_list.rs` and the column: the arrow keys move a highlight and
  Enter opens the highlighted row through the same path a click takes,
  which emits `RowOpening`. The highlight starts from the open row.
- `quit.rs`: the last window closing, the shortcut and the menu each await
  `calls.leave()` and then call `cx.quit()`. gpui's own quit on the last
  window closing, its default on Linux, is turned off, so the leave isn't
  cut short. A quit the system runs (the Dock's Quit, logging out) gets
  gpui's 200 ms shutdown, and the homeserver's delayed leave takes the
  device out of the call within 8 s.
- `ui/`: whatever components the wires name (the call section, the
  5-second error), built on gpui-component where one fits.
- `messages.rs`: the call section's words, the reconnecting line, and one
  sentence per `CallError` naming what failed and why, e.g.
  "loaf.example advertises no call backend (MSC4143)." and
  "livekit-jwt.loaf.example refused the call token: M_FORBIDDEN." A refusal
  that came with a text has it before the code: "… refused the call token:
  Not on the list (M_FORBIDDEN)."
- `mise.toml`: `linux-deps` gains what `webrtc-sys` needs on Ubuntu (clang
  21 from apt.llvm.org, with `clang` and `clang++` made to mean it, since
  `webrtc-sys` calls `clang++` by that name; `libglib2.0-dev`, `libclang-dev`,
  `libjpeg-turbo8-dev`) and what PulseAudio/ALSA playout links. CI's time
  with it is measured on the PR's first run and reported to Chris before
  anything else is asked of CI.

## Tests

- **Core, pure:** which updates of the room are a change of its call; a
  token service that comes back while it is retried (paused clock); what a
  429, a 500 and a proxy's 502 end a call with; a membership that isn't
  taken back, whose delayed leave stays; a membership refused during the
  call; the backends to connect to from a set of memberships; the
  membership's content and state key; a key event's identity and index;
  which errors a refusal or an unreachable host becomes; under a paused
  clock, a token service that can't be reached is given up on after the try
  at 31 s, and one that never answers after a minute; the delayed leave is
  restarted every 5 s and sent again with the membership after a "not
  found", and the membership is extended before it runs out.
- **Core, on `MatrixMockServer` with `FakeMediaEngine`:**
  - joining sends the membership and the delayed leave, connects, and
    reports joining then connected;
  - no backend advertised; token refused; backend unreachable; no audio
    output; membership refused: each ends with its error and leaves no
    membership behind and no connection up; after a refused membership the
    call can be joined again;
  - each request of the join refused by the homeserver, and a store that
    can't say who is in the call, end the join; the same store during the
    call leaves the connections as they are;
  - a call is joining while its token service is tried again;
  - a homeserver without delayed events still joins;
  - a restart and an extension as the homeserver receives them (when they
    are sent is a pure test under a paused clock: the core's own runtime
    can't be paused);
  - a key for the call reaches the engine under the sender's identity; one
    that arrives early is handed over at connect, or once its sender is in
    the call; one for another room, from someone not in the room, or in the
    clear to an encrypted call, is dropped; one whose device leaves the call
    and is back is on its new connection; one from a device outside the
    call never reaches the engine; one that doesn't read is passed over;
  - reconnecting and back; a connection that gives up, a removal and a
    closed room each end the call with their error and send the leave;
  - a person whose membership names no backend, or one whose URL doesn't
    read, is in `unheard` until they leave the call;
  - a second person on another backend gets a connection, and it goes when
    they leave;
  - leaving sends the empty membership and cancels the delayed leave;
    leaving mid-join at each step ends clean;
  - joining a second call leaves the first;
  - joining a text channel is `NotAVoiceChannel`; leaving the room during
    its call or while joining it is `LeftRoom`, which drops the connection;
  - with a connection that never finishes closing, leaving still takes the
    membership back, `leave()` and signing out resolve and the room can be
    joined again, and the end of another connection is reported;
  - each end says whether the call had been joined;
  - signing out while in a call leaves it and ends the statuses.
- **Core, more:** one backend of two refusing leaves the call connected
  with that backend in `unheard`; two failing are both in it; every backend
  failing at join ends the call; one up and one whose token service gives no
  answer is connected at once, with `unheard` empty until that one gives up;
  leaving meanwhile leaves nothing connected; a failed backend tried again
  is in `unheard` meanwhile only for people it failed for; a refused repeat
  or extension of the membership ends the call (paused clock), and a 429
  isn't a refusal;
  a kept key outlasts a member list that can't be read.
- **Desktop, the column:** the arrow keys move the highlight and open
  nothing; Enter opens the highlighted row, text or voice, as a click does.
- **Desktop, `TestAppContext`, fake engine:** clicking a voice row shows
  its people and the call section loading, then connected; the section
  stays with a text channel open; the lock shows for an encrypted call;
  leave removes the section; reconnecting shows its toast until the call
  is back; a call that ends with an error shows a red toast that is gone
  after 5 s; two errors at once are two toasts, each gone 5 s after it
  came; "can't reach" still shows while sync is down; clicking another voice row
  switches; quitting while joined leaves.
- **By running the app:** a real call joined on macOS with another client
  in it, audio heard by Chris; screenshots of joining, joined and left.
  Which room and when is Chris's call: the debug app is his own account.
  Linux audio is Chris's to check.

## MSCs

`docs/mscs.md` changes:

| MSC | What for | Homeserver | Feature |
|---|---|---|---|
| MSC4143 (MatrixRTC), with MSC3401's call member event | Who is in a call; this device's membership; which call backend the homeserver has | Must advertise a backend to join; not required to see who is in a call | Voice channels |
| MSC4195 (LiveKit transport) | The call backend: a LiveKit SFU and its token service | Its deployment must run both | Joining a call |
| MSC4140 (delayed events) | Leaving the call when the app dies | Not required | Joining a call |

A homeserver that advertises no backend is `NoBackend`, naming the server
and MSC4143.

## Order of the work

One plan. Core, the LiveKit adapter, the column's open action and the quit
path come first, so the real call can be tried early: whether a current
Element Call publisher is heard through `/sfu/get` (its `room` is the
Matrix room id) is checked with Chris and a second client before the rest
is built. If nobody is heard, the work stops and the token endpoint goes
back to Chris as a decision. The call section and the red error are built
last, from the published wires; a joined call is left with the call
section's leave control, by opening another voice channel, or by quitting.

## Left to the builder

- Module layout and private names in `calls`.
- Whether the active call's task is one `select!` loop or several tasks.
- How the fake engine is scripted.
- The exact `focus_active` value sent (what interoperates with Element
  Call 0.30.2 and parses in ruma 0.35.2).
- How the desktop holds the 5 s countdown.

## Calls made while writing this

Marked so Chris can overrule them:

- When one person's backend fails the call stays up and the red error
  shows (Chris: "Don't hide the error. Use a red toast."); read as the
  call going on, since everyone else is audible.
- Status is `None` as soon as the call is left; the connections close and
  the leave requests finish after, those on the SDK's short retry.
- `/sfu/get` is retried by us for about a minute (see Errors).
- `Ended` stays core's status until the next join; the 5 s is the app's.
- The lock means the room is encrypted, which is when media is.
- The lock also shows while an encrypted call is being joined; the
  component spec's Joining state doesn't say. Awaiting Chris's
  confirmation.
- Keys that come as room events are ignored.
- Every backend is reached through `/sfu/get`, the endpoint every
  lk-jwt-service version serves; whether a current Element Call publisher
  is heard through it is checked in the real call before the rest is
  polished.
- This device sends no media key.
- The membership is re-sent before its 4 h expiry.
- `livekit` is a dependency of `loaf-desktop` on both macOS and Linux.
