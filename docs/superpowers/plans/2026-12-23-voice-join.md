# Voice Join Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person opens a joined voice channel in the desktop app, is joined to its call, hears the others, and leaves from a call section by the profile card.

**Architecture:** `loaf-core` gains a `calls` module that owns everything Matrix about a call (backend discovery, the `/sfu/get` token exchange, the membership and its delayed leave, media keys, the call's status) and a `MediaEngine` port. `loaf-desktop` implements the port with `livekit` under `platform/`, corrects the channel column's open action, and draws the call section from the wires.

**Tech Stack:** Rust 1.100, matrix-sdk =0.19.1 (ruma 0.17 types), tokio, `livekit` =0.15.0 (desktop only), GPUI 0.3.14 / gpui-component 0.11.0, wiremock via `MatrixMockServer`.

**Spec:** `docs/superpowers/specs/2026-12-23-voice-join-design.md`

## Global Constraints

- matrix-sdk and matrix-sdk-ui stay at `=0.19.1`, with no new feature flags.
- `livekit = "=0.15.0"` is a dependency of `loaf-desktop` only; `loaf-core` links no libwebrtc and names no LiveKit type.
- No LiveKit or matrix-sdk type in core's public API.
- Workspace lints: `unsafe` forbidden; no `unwrap`/`expect`/`panic`/indexing, float arithmetic or `as` casts outside tests.
- `docs/rust-style.md`: conversions are `From`/`TryFrom`; types build themselves; functions are named for what they do; unit tests in `mod unit_tests`, integration tests in `tests/integration/`.
- No test of a constant against its own literal.
- No retry, timeout or queue of ours over one an SDK runs. The two timers that are ours by protocol: the delayed leave's restart (5 s; delay 8 s) and the membership re-send before its 4 h expiry. The one retry that is ours: `/sfu/get`, on `retry::next_retry` waits, for at most 60 s.
- Every on-screen string is in `crates/loaf-desktop/src/messages.rs`; an error is one sentence naming what failed and why in real terms; no emoji.
- Features draw only with `ui/` components.
- Listen-only: nothing publishes, no microphone is opened, this device sends no media key.
- Run tests with `mise exec -- ~/.local/share/mise/installs/cargo-cargo-nextest/0.9.152/bin/cargo-nextest nextest run --workspace --locked` (written `NEXTEST` below; `mise run check`'s test step fails on this Mac). Lint with `mise run lint`.
- Commit trailer: `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`. Commits say what the thing does. No push without Chris's OK.
- The spec is updated in the same commit as any decision that departs from it.

## Review Focus

1. A media key event with an index over 255, a key that isn't base64, or no `claimed_device_id`: dropped and logged, the call goes on. (Task 1)
2. Another person's membership with no `foci_preferred`, or a `livekit_service_url` that isn't a URL: that person is skipped, everyone else is connected. (Task 1)
3. A `livekit_service_url` with a path or a trailing slash (`https://rtc.example/livekit/jwt/`): `/sfu/get` is appended to the path, not put in place of it. (Task 1)
4. This device's own membership left in the room by a run that crashed: joining replaces it, and it is not read as another person's backend. (Task 2)
5. Two voice rows opened one right after the other, the first still joining: only the second call is active afterwards, and the first room holds no membership of this device. (Task 4)

---

## File structure

`crates/loaf-core/src/`
- `ports/media_engine.rs` (new): the `MediaEngine` and `MediaConnection` traits, `MediaEvent`, `MediaEnd`, `MediaError`.
- `calls.rs` (new): the public API: `Calls`, `CallStatuses`, `CallStatus`, `Call`, `CallConnection`, `CallError`.
- `calls/backends.rs` (new): `Backend` and which backends a call's memberships ask for. Pure.
- `calls/keys.rs` (new): `MediaKey`, read from a to-device event's JSON. Pure.
- `calls/token.rs` (new): the `/sfu/get` exchange and its retry.
- `calls/sdk.rs` (new): everything that names matrix-sdk types: transports, memberships read and sent, the delayed leave, the to-device handler, error conversions.
- `calls/active.rs` (new): the task of one call: its connections, timers and status.
- `rooms.rs`, `rooms/service.rs`, `core.rs`, `fakes.rs`, `test_support.rs`, `lib.rs`: wiring, the fake engine, mock answers.

`crates/loaf-desktop/src/`
- `platform/media_engine.rs` (new): `LiveKitEngine`.
- `bridge.rs`: `observe_call`. `ui/row_list.rs`: highlight and open. `features/shell.rs`, `features/shell/call_section.rs` (new), `ui/` components the wires name, `messages.rs`, `startup.rs`.

---

### Task 1: The port, the API types and the pure rules

**Files:**
- Create: `crates/loaf-core/src/ports/media_engine.rs`, `crates/loaf-core/src/calls.rs`, `crates/loaf-core/src/calls/backends.rs`, `crates/loaf-core/src/calls/keys.rs`
- Modify: `crates/loaf-core/src/ports.rs`, `crates/loaf-core/src/lib.rs`, `crates/loaf-core/src/core.rs` (`Platform` gains `pub media: Arc<dyn MediaEngine>`), `crates/loaf-core/src/fakes.rs`, core's tests that build a `Platform`

`Platform` gaining a field stops `loaf-desktop` compiling until it supplies one, so Task 5 (the adapter) is done straight after this task's steps 1-4 and the two are committed together. Tasks 2-4 follow.

**Interfaces — Produces:**

```rust
// ports/media_engine.rs
#[async_trait]
pub trait MediaEngine: Send + Sync {
    async fn connect(&self, url: &str, token: &str, encrypted: bool)
        -> Result<Box<dyn MediaConnection>, MediaError>;
}
#[async_trait]
pub trait MediaConnection: Send + Sync {
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>);
    async fn next_event(&mut self) -> Option<MediaEvent>;
    async fn disconnect(self: Box<Self>);
}
pub enum MediaEvent { Reconnecting, Reconnected, Ended(MediaEnd) }
pub enum MediaEnd { Unreachable, Removed, Closed, Other(String) }
#[derive(thiserror::Error)]
pub enum MediaError {
    #[error("can't reach the call backend")] Unreachable,
    #[error("the call backend failed: {message}")] Other { message: String },
}

// calls.rs  (all Clone + Debug + PartialEq + Eq)
pub enum CallStatus { None, Active(Call), Ended { room: RoomId, error: CallError } }
pub struct Call { pub room: RoomId, pub encrypted: bool, pub connection: CallConnection, pub unheard: Vec<CallError> }
pub enum CallConnection { Joining, Connected, Reconnecting }
#[derive(thiserror::Error)]
pub enum CallError {
    NoBackend { server: String },
    TokenRefused { service: String, code: String, text: String },
    MembershipRefused { code: String, text: String },
    Removed,
    CallClosed,
    HomeserverUnreachable { server: String },
    TokenServiceUnreachable { service: String },
    BackendUnreachable { host: String },
    NotAVoiceChannel,
    Other { code: String, text: String },
}
// `service` and `host` are host names (no scheme, no path), as the app shows them.

// calls/backends.rs
pub(crate) struct Backend { service_url: Url }
impl Backend {
    pub(crate) fn host(&self) -> String;
    /// `{service_url}/sfu/get`, the path appended.
    pub(crate) fn token_url(&self) -> Url;
}
impl TryFrom<&str> for Backend { type Error = url::ParseError; }
/// The distinct backends of `others` (each member's first preferred one, in
/// join order), or `own` alone when there are none.
pub(crate) fn backends_to_connect(own: &Backend, others: &[Option<Backend>]) -> Vec<Backend>;

// calls/keys.rs
pub(crate) struct MediaKey { pub room: RoomId, pub identity: String, pub index: u8, pub key: Vec<u8> }
/// From the content of an `io.element.call.encryption_keys` to-device event sent by `sender`.
impl MediaKey { pub(crate) fn read(sender: &UserId, content: &serde_json::Value) -> Option<Self>; }

// fakes.rs (test-support)
pub struct FakeMediaEngine { .. }
impl FakeMediaEngine {
    pub fn new() -> Arc<Self>;
    /// The next connect to a URL containing `host` fails with `error`.
    pub fn fail_connects_to(&self, host: &str, error: MediaError);
    /// The connection to `host` reports `event` next.
    pub fn emit(&self, host: &str, event: MediaEvent);
    /// Holds every connect until `release_connects`.
    pub fn hold_connects(&self);
    pub fn release_connects(&self);
    pub fn connections(&self) -> Vec<FakeConnection>; // url, token, encrypted, keys: Vec<(String, u8, Vec<u8>)>, disconnected: bool
}
```

- [ ] **Step 1: Write the failing unit tests** (in each file's `mod unit_tests`)

```rust
// backends.rs
#[test] fn an_empty_call_connects_to_the_homeservers_own_backend()   // others = [] -> [own]
#[test] fn people_on_one_backend_need_one_connection()               // two members, same URL -> len 1
#[test] fn people_on_two_backends_need_both_in_join_order()
#[test] fn a_member_with_no_backend_is_skipped()                     // [None, Some(b)] -> [b]
#[test] fn the_token_url_keeps_the_services_path() {
    let backend = Backend::try_from("https://rtc.example/livekit/jwt/").unwrap();
    assert_eq!(backend.token_url().as_str(), "https://rtc.example/livekit/jwt/sfu/get");
    assert_eq!(Backend::try_from("https://rtc.example").unwrap().token_url().as_str(), "https://rtc.example/sfu/get");
}
#[test] fn a_service_url_that_is_no_url_is_refused()                 // Backend::try_from("livekit") is Err

// keys.rs
#[test] fn a_key_is_read_for_its_senders_device() {
    // content {"room_id":"!v:x","member":{"claimed_device_id":"DEV"},"keys":{"index":3,"key":"AAECAw"}}
    // sender @a:x -> identity "@a:x:DEV", index 3, key [0,1,2,3], room !v:x
}
#[test] fn an_index_past_255_is_no_key()
#[test] fn a_key_that_isnt_base64_is_no_key()
#[test] fn a_key_with_no_claimed_device_is_no_key()
```

- [ ] **Step 2: Run them, expect compile failure** — `NEXTEST -p loaf-core --features test-support --lib calls`
- [ ] **Step 3: Implement the types above.** `CallError`'s `Display` is core's own log text (the app words errors in `messages.rs`). Base64 is unpadded standard, decoded with `matrix_sdk::ruma::serde::Base64` (already in the tree). `Calls`, `CallStatuses` and the `Rooms::calls` method come in Task 2.
- [ ] **Step 4: Run the tests, expect PASS.**
- [ ] **Step 5: Do Task 5 steps 1-3, then commit both** — `feat(core): the media port and a call's types` and `feat(desktop): LiveKit carries a call's media`.

### Task 2: Joining and leaving

**Files:**
- Create: `crates/loaf-core/src/calls/sdk.rs`, `crates/loaf-core/src/calls/token.rs`, `crates/loaf-core/src/calls/active.rs`, `crates/loaf-core/tests/integration/calls.rs`
- Modify: `crates/loaf-core/src/calls.rs`, `crates/loaf-core/src/rooms.rs`, `crates/loaf-core/src/rooms/service.rs`, `crates/loaf-core/src/session/lifecycle.rs` (the service gets `platform.media`), `crates/loaf-core/src/test_support.rs`, `crates/loaf-core/tests/integration/main.rs`

**Interfaces — Consumes:** Task 1's types. **Produces:**

```rust
impl Rooms { #[must_use] pub fn calls(&self) -> Calls; }
#[derive(Clone)] pub struct Calls { .. }
impl Calls {
    pub fn join(&self, room: &RoomId);
    pub fn leave(&self) -> impl Future<Output = ()> + Send + use<>;
    #[must_use] pub fn status(&self) -> CallStatuses;
}
/// First `next()` yields the status now; `None` once the account is signed out.
pub struct CallStatuses { .. }
impl CallStatuses { pub async fn next(&mut self) -> Option<CallStatus>; }

// calls/token.rs
pub(crate) struct CallToken { pub url: String, pub jwt: String }
pub(crate) enum TokenError { Refused { code: String, text: String }, Unreachable }
/// One POST to `backend.token_url()` with `{room, openid_token, device_id}`.
pub(crate) async fn request_token(http: &reqwest::Client, backend: &Backend, room: &str, openid: &OpenIdToken, device: &str) -> Result<CallToken, TokenError>;

// test_support.rs
/// A homeserver that advertises `service_url` as its LiveKit transport (MSC4143
/// unstable endpoint), hands out OpenID tokens, and accepts state events.
pub async fn mount_call_backend(server: &MatrixMockServer, service_url: &str) -> CallHomeserver;
impl CallHomeserver {
    pub fn advertise_nothing(&self);
    pub fn refuse_membership(&self, errcode: &str, error: &str);
    pub fn lack_delayed_events(&self);           // delayed sends answer M_UNRECOGNIZED
    pub fn memberships_sent(&self, room: &str) -> Vec<serde_json::Value>;   // bodies, in order; `{}` is a leave
    pub fn delayed_leaves_scheduled(&self) -> usize;
    pub fn delay_restarts(&self) -> usize;
    pub fn delay_cancels(&self) -> usize;
    pub fn forget_delays(&self);                 // restarts answer M_NOT_FOUND
}
/// A token service on its own wiremock server.
pub async fn start_token_service() -> TokenService;
impl TokenService {
    pub fn url(&self) -> String;
    pub fn refuse(&self, status: u16, errcode: &str, error: &str);
    pub fn go_dark(&self);                       // connections refused from here on
    pub fn requests(&self) -> Vec<serde_json::Value>;
}
```

The answered `{url, jwt}` is `wss://sfu.<n>.test` and `"jwt"`, so `FakeMediaEngine` can be asked about a host.

- [ ] **Step 1: Write the failing integration tests** (`tests/integration/calls.rs`; each signs in with `support.rs`'s helpers, syncs one `SyncedRoom::voice("!v:x", "Lounge")`)

```rust
#[tokio::test] async fn joining_reports_joining_then_connected()
//   statuses: None, Active{Joining}, Active{Connected}; engine has 1 connection, encrypted == false
#[tokio::test] async fn joining_sends_the_membership_and_schedules_the_leave()
//   memberships_sent == [one body with application "m.call", call_id "", scope "m.room",
//   device_id == this device, foci_preferred[0].livekit_service_url == service url, expires 14_400_000];
//   the PUT's state key is "_{user}_{device}_m.call"; delayed_leaves_scheduled == 1
#[tokio::test] async fn the_token_request_names_the_room_and_device()
//   token service request: room == "!v:x", device_id == this device, openid_token.access_token present
#[tokio::test] async fn an_encrypted_rooms_call_is_encrypted()         // Call.encrypted and the connection's flag
#[tokio::test] async fn leaving_disconnects_and_takes_the_membership_back()
//   after leave().await: status None, connection disconnected, memberships_sent ends with {}, delay_cancels == 1
#[tokio::test] async fn a_homeserver_without_delayed_events_still_joins()
#[tokio::test] async fn leaving_before_the_backend_connects_leaves_nothing_behind()
//   hold_connects, join, wait Joining, leave -> None; release; no connection left up, no membership held
#[tokio::test] async fn joining_the_call_the_account_is_in_changes_nothing()   // one membership, one connection
#[tokio::test] async fn a_text_channel_has_no_call_to_join()           // Ended{error: NotAVoiceChannel}
#[tokio::test] async fn a_membership_this_device_left_behind_is_replaced()
//   room synced `in_call(&[CallDevice for this user+device])` with another service url:
//   the engine connects to the homeserver's own backend only (Review Focus 4)
#[tokio::test] async fn signing_out_in_a_call_leaves_it()              // statuses end; membership taken back
```

- [ ] **Step 2: Run, expect FAIL** — `NEXTEST -p loaf-core --features test-support --test integration calls`
- [ ] **Step 3: Implement.**
  - `calls/sdk.rs`: `own_backend(client) -> Result<Backend, CallError>` over `Client::discover_rtc_transports`; `other_backends(room, own_user, own_device) -> Vec<Option<Backend>>` from the stored `CallMemberEventContent`s' active memberships; `send_membership`, `schedule_leave -> Option<DelayId>` (`None` when the homeserver answers `M_UNRECOGNIZED` or 404), `restart_leave`, `cancel_leave`, `take_membership_back`, each one `Client::send`/`Room::send_state_event_for_key` call; leave-side requests use `RequestConfig::short_retry()`. `From<&matrix_sdk::Error>`/`From<&HttpError>` for `CallError` (reuse `session::sdk`'s `Unreachable` conversions to tell unreachable from refused).
  - `calls/active.rs`: one task per call, spawned on `CoreRuntime`, holding a `watch::Sender<CallStatus>`; `join` aborts and cleans up the task of any other call first (a switch), without awaiting that call's leave requests.
  - `RoomsService` owns the `Calls` state and ends it in `stop`.
- [ ] **Step 4: Run, expect PASS.**
- [ ] **Step 5: Commit** — `feat(core): joining and leaving a voice channel's call`

### Task 3: Every way a join fails

**Files:** Modify `crates/loaf-core/src/calls/active.rs`, `calls/token.rs`, `calls/sdk.rs`, `tests/integration/calls.rs`

**Interfaces — Produces:** `pub(crate) async fn request_token_until_reached(..) -> Result<CallToken, TokenError>` in `token.rs`: `request_token`, tried again after `retry::next_retry` waits while it is `Unreachable` and less than 60 s have passed since the first try.

- [ ] **Step 1: Write the failing tests** (tokio's paused clock where time passes)

```rust
#[tokio::test] async fn a_homeserver_with_no_backend_says_so()
//   advertise_nothing -> Ended{error: NoBackend{server: "<mock host>"}}; no membership sent; no token asked
#[tokio::test] async fn a_refused_token_ends_the_join()
//   refuse(403, "M_FORBIDDEN", "not in room") -> Ended{TokenRefused{service: host, code: "M_FORBIDDEN", text: "not in room"}}
#[tokio::test(start_paused = true)] async fn a_dark_token_service_is_tried_for_a_minute()
//   go_dark -> still Active{Joining} after 30 s; Ended{TokenServiceUnreachable{service}} after 61 s; more than one request tried
#[tokio::test] async fn a_backend_that_cant_be_reached_ends_the_join()
//   fail_connects_to(host, MediaError::Unreachable) -> Ended{BackendUnreachable{host}}
#[tokio::test] async fn a_refused_membership_ends_the_join()
//   refuse_membership("M_FORBIDDEN", "no power") -> Ended{MembershipRefused{..}}; the connection is disconnected
#[tokio::test] async fn each_failed_join_leaves_no_membership_and_no_connection()   // table over the four above
#[tokio::test] async fn a_failed_join_can_be_joined_again()            // Ended, then join -> Connected
```

- [ ] **Step 2: Run, expect FAIL.** **Step 3: Implement** the error paths and the retry. **Step 4: PASS.**
- [ ] **Step 5: Commit** — `feat(core): a join that fails says what failed`

### Task 4: While in the call

**Files:** Modify `crates/loaf-core/src/calls/active.rs`, `calls/sdk.rs`, `test_support.rs` (a to-device answer in sync: `SyncedToDevice::call_key(sender, device, room, index, key)`, delivered unencrypted, which the handler accepts in tests as the SDK delivers plain to-device events to the same handler), `tests/integration/calls.rs`

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test(start_paused = true)] async fn the_scheduled_leave_is_put_off_while_in_the_call()
//   after 16 s: delay_restarts >= 3
#[tokio::test(start_paused = true)] async fn a_leave_the_homeserver_already_sent_is_undone()
//   forget_delays; after 6 s: memberships_sent has a second join body; delayed_leaves_scheduled == 2
#[tokio::test(start_paused = true)] async fn the_membership_is_sent_again_before_it_runs_out()
//   after 4 h: a second join body, sent before 14_400_000 ms have passed
#[tokio::test] async fn a_persons_key_reaches_the_backend_under_their_identity()
//   sync a call_key from @b:x device B (who is in the call) -> connection.keys == [("@b:x:B", 0, key)]
#[tokio::test] async fn a_key_that_comes_before_the_connection_is_kept()   // hold_connects, key, release -> same
#[tokio::test] async fn a_key_for_another_room_or_from_outside_the_call_is_dropped()
#[tokio::test] async fn a_dropped_connection_reconnects()
//   emit Reconnecting -> Active{Reconnecting}; emit Reconnected -> Active{Connected}
#[tokio::test] async fn a_connection_that_gives_up_ends_the_call()
//   emit Ended(Unreachable) -> Ended{BackendUnreachable{host}}; membership taken back; delay cancelled
#[tokio::test] async fn being_removed_and_a_closed_room_end_the_call()   // Removed -> Removed; Closed -> CallClosed
#[tokio::test] async fn a_person_on_another_backend_gets_a_connection_and_loses_it()
//   sync @c:y joining with service url 2 -> 2 connections; sync them leaving -> the second disconnected
#[tokio::test] async fn one_backend_failing_leaves_the_call_up()
//   @c:y's token service refuses -> still Active{Connected}, unheard == [TokenRefused{service: host2, ..}]; a third person on a dark backend makes it two entries; @c:y leaving empties theirs
#[tokio::test] async fn every_backend_failing_at_join_ends_the_call()
#[tokio::test] async fn joining_a_second_call_leaves_the_first()
//   two voice rooms: after join(a), join(b): status Active{room b}; room a's memberships end with {}
#[tokio::test] async fn two_joins_in_a_row_end_in_the_second_only()      // hold_connects, join(a), join(b), release (Review Focus 5)
```

- [ ] **Step 2: FAIL.** **Step 3: Implement:** the restart and expiry timers, the to-device handler (`Client::add_event_handler` for `Raw<AnyToDeviceEvent>`, filtered to type `io.element.call.encryption_keys`, removed with the call), the room-update watch that recomputes `backends_to_connect`, the event loop over every connection's `next_event`. **Step 4: PASS.**
- [ ] **Step 5: Commit** — `feat(core): a call keeps itself joined, keyed and connected`

### Task 5: The LiveKit adapter

**Files:**
- Create: `crates/loaf-desktop/src/platform/media_engine.rs`
- Modify: `crates/loaf-desktop/Cargo.toml` (`livekit = { version = "=0.15.0", default-features = false, features = ["native", "rustls-tls-native-roots"] }` under the macOS-and-Linux target), `Cargo.lock`, `crates/loaf-desktop/src/platform.rs`, `crates/loaf-desktop/src/startup.rs` (`Platform { media: Arc::new(LiveKitEngine::new()) , .. }`), desktop test support (tests pass `FakeMediaEngine`), `mise.toml` (`linux-deps` gains `clang-21` from apt.llvm.org with `CC`/`CXX` set for the build, `libglib2.0-dev libclang-dev libjpeg-turbo8-dev libasound2-dev libpulse-dev`)

**Interfaces — Produces:** `pub struct LiveKitEngine` implementing `MediaEngine`; `impl From<livekit::DisconnectReason> for MediaEnd`; `impl From<&livekit::RoomError> for MediaError`.

- [ ] **Step 1: Write the failing unit tests**

```rust
#[test] fn a_removal_a_closed_room_and_a_lost_signal_end_differently()
//   ParticipantRemoved -> Removed; RoomDeleted and RoomClosed -> Closed; SignalClose, JoinFailure, UnknownReason -> Unreachable;
//   DuplicateIdentity -> Other(_)
#[test] fn a_connect_that_reaches_nothing_is_unreachable()
//   Room::connect("wss://nothing.invalid", ..) through LiveKitEngine -> Err(MediaError::Unreachable)   (needs no audio device)
```

- [ ] **Step 2: FAIL.**
- [ ] **Step 3: Implement.** `connect`: `RoomOptions { auto_subscribe: true, encryption: encrypted.then(|| E2eeOptions { key_provider: KeyProvider::new(KeyProviderOptions { ratchet_window_size: 10, key_ring_size: 256, key_derivation_algorithm: HKDF, .. }), encryption_type: Gcm }), ..default }`, publishing nothing. `PlatformAudio::new()` is created with the first connection and released with the last (playout only: `start_recording` is never called). The connection forwards `RoomEvent::Reconnecting`, `Reconnected`, `Disconnected { reason }`; `set_key` calls `KeyProvider::set_key`. Read `livekit-0.15.0/examples/platform_audio.rs` and `src/room/e2ee/` under `~/.cargo/registry/src/` for the exact field names before writing.
- [ ] **Step 4: PASS**, and `cargo build --workspace --all-targets --locked` passes.
- [ ] **Step 5: Commit** (with Task 1, see there).

### Task 6: Opening a row, joining on open, leaving on quit

**Files:** Modify `crates/loaf-desktop/src/ui/row_list.rs`, `crates/loaf-desktop/src/features/shell.rs`, `crates/loaf-desktop/src/bridge.rs`, `crates/loaf-desktop/src/startup.rs`, `crates/loaf-desktop/tests/integration/voice.rs`, `channel_list.rs`

**Interfaces — Produces:**

```rust
// row_list.rs: `selected` stays "the open row". New: `highlighted: Option<SharedString>`,
// moved by SelectUp/SelectDown over pickable rows, drawn with the row's hover look and the focus ring.
// One path opens a row: fn open(&mut self, key: SharedString, cx) { self.selected = Some(key); cx.notify() },
// called by the row's on_click and by gpui_base::actions::Confirm (Enter) on the highlighted row.
// bridge.rs
pub fn observe_call(rooms: &Rooms, cx: &mut App) -> Entity<ObservedCall>;
impl ObservedCall { pub fn status(&self) -> &CallStatus; pub fn join(&self, room: &RoomId); pub fn leave(&self, cx: &App) -> Task<()>; }
```

- [ ] **Step 1: Write the failing tests**

```rust
// row_list.rs unit tests (replace down_and_up_move_the_selection_past_sections)
#[gpui::test] fn down_and_up_move_the_highlight_and_open_nothing(cx)    // after two downs: selection() == None, "list-row design highlighted" drawn
#[gpui::test] fn enter_opens_the_highlighted_row(cx)                    // down, enter -> selection() == Some("general")
#[gpui::test] fn a_click_and_enter_open_a_row_the_same_way(cx)          // both end with the same selection and one notify each
// tests/integration/voice.rs (fake engine, mount_call_backend)
#[gpui::test] async fn opening_a_voice_row_joins_its_call(cx)           // click "Lounge": pane shows its people; fake engine has a connection
#[gpui::test] async fn enter_on_a_voice_row_joins_too(cx)
#[gpui::test] async fn opening_a_text_row_in_a_call_leaves_nothing(cx)  // still one connection, not disconnected
#[gpui::test] async fn opening_another_voice_row_switches_calls(cx)
#[gpui::test] async fn quitting_in_a_call_leaves_it(cx)                 // run the quit closure: membership taken back before quit is recorded
```

- [ ] **Step 2: FAIL.** **Step 3: Implement.** In `Shell::open_selected_room`, a row whose channel is `ChannelKind::Voice` also calls `ObservedCall::join`. `startup.rs`'s quit closure: `cx.spawn` that awaits `leave` then `cx.quit()`. Existing tests that drive the column by arrow keys are changed to match. **Step 4: PASS** (`NEXTEST -p loaf-desktop`).
- [ ] **Step 5: Commit** — `feat(desktop): opening a voice channel joins its call` and `fix(desktop): arrow keys highlight a row and Enter opens it`

### Task 7: The real call (gate)

- [ ] **Step 1:** `mise run lint` and the full `NEXTEST` run pass.
- [ ] **Step 2:** `pgrep -fl "Loaf Chat|loaf-desktop"`; if anything runs, ask Chris before going on. `mise run bundle`.
- [ ] **Step 3:** Ask Chris which voice channel and when, and for a second client (Element Call or Element X) to be in it and talking. Open the debug app, open that channel. Chris confirms what he hears. Screenshot the app joined. Quit; confirm on the other client that this device left.
- [ ] **Step 4:** If nobody is heard: stop. Bring Chris what the LiveKit connection reported (participants seen, tracks, decryption failures from the log) and the decision on MSC4195's `get_token`. Otherwise go on.

### Task 8: The call section and the toasts

**Files:** Create `crates/loaf-desktop/src/features/shell/call_section.rs`, `crates/loaf-desktop/src/features/shell/toasts.rs` and the `ui/` components the wires name (CallSection, the danger IconButton); modify `features/shell.rs`, `messages.rs`, `tests/integration/voice.rs`

**Interfaces — Produces:**

```rust
// features/shell/toasts.rs: the toasts in the banner slot, newest first.
pub struct Toasts { .. }                       // an Entity the shell holds
pub enum ToastLife { UntilCleared, Timed }     // Timed is 5 s
pub struct ToastKey(SharedString);             // names a toast's cause, e.g. "sync", "call connection", "call error 3"
impl Toasts {
    /// Shows `banner` under `key`, in place of any toast with that key; a timed one leaves by itself.
    pub fn show(&mut self, key: ToastKey, life: ToastLife, banner: Banner, cx: &mut Context<Self>);
    /// Takes the toast `key` away; nothing when there is none.
    pub fn clear(&mut self, key: &ToastKey, cx: &mut Context<Self>);
}
```

The shell shows "can't reach" (key per cause, `UntilCleared`) and clears it when sync is back; "lost connection" the same from the call's status; a `Timed` Danger toast for `CallStatus::Ended` and for each entry that newly appears in `Call::unheard`, each under a key of its own.

**Interfaces — Consumes:** `ObservedCall`. The component names, icons and words come from the published boards and the design system's spec for them; read both before step 1 and write the exact selectors and strings into the tests.

- [ ] **Step 1: Write the failing tests**

```rust
#[gpui::test] async fn the_call_section_loads_then_shows_the_call(cx)     // hold_connects: loading drawn; release: not drawn; the channel's name is
#[gpui::test] async fn the_call_section_stays_with_a_text_channel_open(cx)
#[gpui::test] async fn an_encrypted_call_shows_the_lock(cx)               // and an unencrypted one doesn't
#[gpui::test] async fn leave_takes_the_section_away(cx)                   // click leave: section gone, connection disconnected
#[gpui::test] async fn leave_works_while_joining(cx)
#[gpui::test] async fn a_lost_connection_says_it_is_reconnecting(cx)      // emit Reconnecting / Reconnected
#[gpui::test] async fn a_call_that_ends_with_an_error_shows_it_for_five_seconds(cx)   // emit Ended(Removed): red toast drawn, section gone; advance 5 s: gone
#[gpui::test] async fn one_persons_backend_failing_shows_the_error_and_keeps_the_call(cx)
// toasts.rs unit tests
#[gpui::test] fn a_timed_toast_leaves_after_five_seconds_and_a_permanent_one_stays(cx)
#[gpui::test] fn two_timed_toasts_each_keep_their_own_five_seconds(cx)       // show a; advance 3 s; show b; advance 2 s: only b; advance 3 s: none
#[gpui::test] fn the_newest_toast_is_on_top(cx)
#[gpui::test] fn showing_a_key_again_replaces_that_toast_only(cx)
#[gpui::test] fn clearing_takes_only_that_toast(cx)
#[gpui::test] async fn cant_reach_still_shows_while_sync_is_down(cx)         // the existing banner's tests, through Toasts
// messages.rs unit test
#[test] fn each_call_error_names_what_failed()   // table: every CallError variant's sentence contains its server/service/code fields
```

- [ ] **Step 2: FAIL.** **Step 3: Implement.** The 5 s countdown is the shell's (`cx.spawn` with the background executor's timer, cancelled by the next status). **Step 4: PASS.**
- [ ] **Step 5: Commit** — `feat(desktop): the call section by the profile card`

### Task 9: Docs, the gate, QA, review

- [ ] **Step 1:** `docs/mscs.md`: the three rows from the spec's MSCs section (MSC4143's row replaced, MSC4195 and MSC4140 added). The spec's status and Wires lines brought up to date. Commit — `docs: the MSCs a call relies on`.
- [ ] **Step 2:** `mise run lint`; `mise exec -- cargo build --workspace --all-targets --locked`; full `NEXTEST`. All pass.
- [ ] **Step 3:** With Chris (room and time his call): screenshots of joining, joined (light and dark where he switches appearance), reconnecting if it can be provoked, and left; Chris confirms audio.
- [ ] **Step 4:** `superpowers:requesting-code-review` over every commit of the branch; fix every Critical and Important finding and every code-shape finding in one batch; a second round only over that batch's diff if it added behaviour.
- [ ] **Step 5:** Move nothing on the card; report to Chris: what was verified, what was not (Linux build and audio, CI time), and ask before any push.
