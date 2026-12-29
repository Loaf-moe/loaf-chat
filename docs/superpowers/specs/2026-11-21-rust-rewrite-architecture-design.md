# Loaf Chat, native: architecture

Loaf Chat is being rewritten without Flutter: a Rust core that owns all
application state, a GPUI desktop app for Linux, macOS and Windows, and a
SwiftUI app for iOS. This spec fixes the architecture every feature is built
on. Features themselves are specced one at a time as they are ported.

## Why

The Dart build performs badly on Linux. Video from
calls goes through a CPU colour conversion and texture copy on every frame,
and in places falls back to software rendering. A like-for-like test
(`poc/gpui-video` on branch `poc/gpui-video`) measured the replacement path
against flutter_webrtc's:

| 2026-11-20, Ryzen 9 5900X, RX 9070, Wayland | GPUI CPU | Flutter CPU | GPUI GPU | Flutter GPU |
|---|---:|---:|---:|---:|
| 4 × 720p30 | 3.5 | 12.0 | 1.78 | 4.55 |
| 9 × 720p30 | 6.3 | 20.1 | 3.68 | 7.37 |
| 4 × 1080p30 | 5.7 | 20.6 | 2.19 | 7.55 |

CPU is % of one core, GPU the process's own engine time. The Flutter path also
renders BT.709 video with BT.601 colours.

## Ground rules

- **From scratch.** Every feature is designed anew, as Chris wants it. The
  Dart app is not a reference: its behaviour is not matched, and its code,
  tests and documents are not read or ported. Only its UI work and branding
  may be borrowed.
- **Production grade.** Every change is specced, planned and reviewed.
- **Platforms:** Linux, macOS, Windows desktop; iOS. **Android is dropped**:
  no targets, seams or CI.
- **No migrations.** The apps are prerelease. The rewrite starts from a fresh
  sign-in; nothing is read from the Dart app's storage.
- **MSCs, feature by feature.** Each feature's spec identifies every MSC
  relevant to it and decides which to use because they make the feature
  easier to support. `docs/mscs.md` is the full list of MSCs the apps use,
  each marked required of the homeserver or optional, with the feature that
  brought it in.
- **Platform ports.** What differs per platform (keychain, browser,
  notifications, sound, push, CallKit, updates) sits behind a port: a small
  trait the core defines in its own types, which each shell implements. The
  Matrix SDK and livekit are used directly; the core is tested against
  matrix-sdk's own mock server rather than a trait of ours.
- **States are types.** The core reports valid state and offers only the
  transitions that state allows, so invalid states are unrepresentable where
  the types can manage it. It does no waiting or queuing for the UI: the UI
  reacts to state and calls transitions.

## Stack

| Layer | Choice |
|---|---|
| Core | Rust, tokio |
| Matrix | matrix-rust-sdk and matrix-sdk-ui (`SyncService`, `RoomListService`, `Timeline`, `NotificationClient`) |
| Calls | livekit (Rust SDK) on every platform |
| Desktop | GPUI and gpui-component ("GPUIKit", gpui-kit.com), on the `gpui-pre` snapshot gpui-component pins (0.11 and 0.3.14 since desktop sign-in); GPUI forked in-repo |
| iOS | SwiftUI over UniFFI bindings |
| iOS project | XcodeGen (`ios/project.yml`); the `.pbxproj` is generated, not committed |
| Tooling | `mise.toml` pins toolchains and defines every task (build, test, lint, generate); CI only calls `mise run` |

## Repository

```
rust branch
├─ Cargo.toml              workspace; [patch.crates-io] → vendor/
├─ mise.toml
├─ crates/
│  ├─ loaf-core/           logic, ports and the Matrix adapter; no UI or FFI dependencies
│  ├─ loaf-ffi/            UniFFI surface → LoafCore Swift package
│  ├─ loaf-desktop/        GPUI app
│  └─ gpui-fork-tests/     tests for vendor/ (see "The GPUI fork")
├─ vendor/gpui-pre*/       the GPUI fork
├─ vendor/gpui-base/       gpui-component's foundation crate (its text views among it)
├─ ios/                    project.yml; app; Notification Service Extension
└─ docs/superpowers/       specs, plans
```

## 1. The core

**One handle.** A shell calls `Core::start(CoreConfig { data_dir, platform })`
once; `platform` carries the platform adapters (section 5). It returns `Arc<Core>` with one handle per area: `session()`, `rooms()`,
`timeline(room_id)`, `calls()`, `notifications()`, `settings()`.

**Commands in.** Every action is an `async fn` returning
`Result<T, AreaError>`, one `thiserror` enum per area. Errors are typed so a
shell can tell, say, a wrong password from an unreachable server without
parsing text.

**State out.** Single values (session state, call state) are `eyeball`
observables. Lists (rooms, timeline, participants) are `eyeball-im` vectors
emitting `VectorDiff`, so a new message is one `PushBack`. Values are
immutable view models the core defines (`RoomSummary`, `TimelineItem`,
`Participant`, …). No matrix-sdk or livekit type crosses the boundary.

**Runtime.** The core owns a tokio runtime. Each public `async fn` runs its
work on that runtime and returns a future any executor can await, so GPUI's
executor and Swift's concurrency never need tokio.

**Inside.** Each area runs tasks that subscribe to its ports' streams, apply Loaf's
own rules (unread state, mentions, the notifier's decision) and publish view
models. A task that fails publishes an error state; a view is never silently
stale.

**Lifecycle.** The shell reports `core.set_app_state(Foreground | Background)`.
The core uses it for sync and for the notifier.

## 2. Session and sync

One account per install.

**Signing in.** `core.session().discover(input)` returns a `Server`: its
name as typed and its ways in, each a handle that can sign in. There is no
way to sign in without discovering first. The screen discovers **loaf.moe**
on open, so it shows "continue with loaf.moe" (SSO through Kanidm), and the
password form behind a link because loaf.moe advertises `m.login.password`.

- **Another server** is another `discover`: a name, a URL, or a full user id
  of which only the domain is kept. Re-pointing to the server in a typed user
  id, and debouncing it, is the UI's. A server that can't be found or used is
  one failure, "couldn't reach <name>".
- **Ways in** come from the server: OAuth 2.0 where advertised; SSO with its
  identity providers; password only where `m.login.password` is offered.
- **The browser step** goes through `AuthBrowser`:
  `ASWebAuthenticationSession` on iOS and macOS; the system browser and a
  loopback listener on Linux and Windows, with "finish in your browser" while
  waiting.
- **Password errors** are typed: `M_FORBIDDEN` → wrong credentials;
  `M_LIMIT_EXCEEDED` carries `retry_after`, which the UI counts down.
- **One sign-in at a time.** A sign-in that starts during another, or after
  signing in, fails at once. Dropping a sign-in cancels it.

**Keeping the session.** Access and refresh tokens are kept in the platform
keychain (`SecretStore`); on iOS in a keychain group shared with the
extension. matrix-sdk's SQLite store lives in the data directory (on iOS, the
App Group container), encrypted with a key also held in the keychain. A
stored session restores signed in with no network; sync retries.

**Token refresh** is matrix-sdk's. The Matrix adapter reports new tokens and
the core persists them through `SecretStore` at once. The SDK's cross-process refresh lock is enabled so the app and
the iOS extension never race. A refresh in flight is never shown as signed
out.

**Session state**, one observable:

| State | Meaning |
|---|---|
| `SignedOut` | sign-in progress lives in the UI, which awaits the handles |
| `SignedIn { user, device, trust }` | `trust` is `Unknown`, `Unverified` or `Verified`. `Unknown` while keys load is never read as "no identity", so recovery is never offered over a real identity |
| `SoftLoggedOut { user }` | `soft_logout: true`: the device's keys are kept; sign-in is locked to that account ("sign in again as …"). Signing out instead is a separate, confirmed command |
| `SessionRevoked` | the server ended the session; shown, then signed out |

**Signing out** removes this device's pusher, logs out on the server, then
wipes the store and keychain entries. The local wipe happens even when the
server can't be reached.

**Sync.** After sign-in or restore the core starts sync through the Matrix
port; the adapter runs `SyncService`. Its state
(`Running`, `Offline` retrying with backoff, `Error`) is observable. Desktop
keeps syncing in the background. iOS stops sync when backgrounded, leaving it
to push, and resumes in the foreground.

**Rooms.** The core reports spaces and channels as live lists already
shaped for a sidebar: the joined spaces, the open space's rows (categories
and channels), and Home's direct messages and rooms
(`2026-12-11-channel-list-design.md`). They hang off the signed-in handle,
`account.rooms()`. The homeserver must support Simplified Sliding Sync
(MSC4186); one that doesn't is a sync state the apps show. Unread state and
mentions are computed by the core, by rules their own spec sets.

Verification and recovery are a later feature. This spec only requires that
`trust` is correct.

## 3. Desktop

`loaf-desktop` is one binary for Linux, macOS and Windows.

- **`app/`**: startup. Builds the platform adapters, starts the core,
  opens the window, routes session state to sign-in or the shell.
- **`bridge/`**: the only code that subscribes to the core. Each observable
  becomes a GPUI entity updated from a task on GPUI's executor, followed by
  `cx.notify()`; only views reading that entity re-render. `VectorDiff`s are
  applied to a local `Vec`; rooms and timelines render through GPUI's
  virtualized lists. Commands are spawned on the core's futures, errors routed
  to the view that asked.
- **`ui/`**: Loaf's design system over gpui-component: theme tokens for light
  and dark, Lora, Outfit and IBM Plex Mono embedded. Feature code uses these
  components only, never gpui-component directly.
- **`features/<name>/`**: views per feature. No logic.
- **`platform/`**: the desktop implementations of section 5, each added with
  its feature: `keyring` for `SecretStore`; `ASWebAuthenticationSession` via
  objc2 or browser plus loopback for `AuthBrowser`; `UNUserNotificationCenter`,
  Windows toasts, the portal or `org.freedesktop.Notifications` (`zbus`) for
  `Notifications`; each platform's alert player for `Sound`.
- **Video** uses `surface(frame)`: I420 frames on Linux and Windows through
  the fork, `CVPixelBuffer` on macOS through stock GPUI.

Window chrome, single instance and deep links, and the self-updater are later
features within this structure.

### The GPUI fork

GPUI's wgpu renderer (Linux) declared a video pipeline but never drew it, and
`surface()` accepted only `CVPixelBuffer`. The fork:

- adds `VideoStream`, `VideoFrame` and `I420Planes` to `gpui-pre`. A frame
  wraps the decoder's buffer without copying and is validated when made, so the
  renderer cannot read out of bounds. `surface()` takes a `SurfaceSource`: a
  `CVPixelBuffer` on Apple platforms, or a `VideoFrame` on every platform,
  drawn through `Window::paint_surface_source`. A surface can be mirrored and
  has rounded corners; a frame carries the `VideoRotation` that shows it
  upright;
- draws frames in `gpui-pre-wgpu` (`wgpu_video.rs`) and `gpui-pre-apple`
  (`metal_video.rs`): three `R8Unorm` textures per stream, refilled only on a
  new frame generation, streams not painted in a frame freed; YUV→RGB in the
  shader for BT.601 or BT.709, limited or full range. On wgpu the decoder's
  stride goes to `write_texture` as it is, and per-draw bounds, clip and colour
  matrix sit in a dynamic-offset uniform.

It also has the text systems draw emoji with a colour font the app embeds
(`docs/superpowers/specs/2026-12-22-emoji-appearance-design.md`): in
`gpui-pre-apple`, an embedded font can be a fallback and any colour font is
painted in its colours; in `gpui-pre-wgpu`, an emoji font is kept as a
fallback, draws whole keycaps, and replaces an installed font of its name.

On Linux, `gpui-pre-wgpu`'s text system also follows the fonts and the
machine: a variable font is laid out and drawn at the weight asked for, held
to its weight axis; a fallback family draws in its face nearest the text's
weight; `.SystemUIFont` is the family fontconfig picks for `sans-serif`; and
antialiasing (off, grayscale, or subpixel in rgb or bgr order) and hinting are
what fontconfig's rules give the default pattern. The text system rasterises
subpixel masks in that order, so the renderer ignores the order GPUI's Linux
backends report (`Xft.rgba` on X11, the output's subpixel on Wayland).

In `gpui-pre`, an `img` playing an animated image redraws its view once when
the shown frame's delay ends, on a timer, instead of asking for a frame at
every display refresh; it reads the time from the executor's clock, which
tests advance. It plays only while its window is focused and visible, and a
window shown again redraws, so a stopped image picks up. `playing(bool)`
sets whether an image plays in place of the app's reduced-motion setting.
Under `test-support`, `Window::painted_sprites` reports each monochrome and
subpixel sprite the last frame painted (its glyphs and SVGs), where and in
what color, so a test run with a real text system can check what text shows.

In `gpui-base`, a `TextView` covers a spoiler: an HTML `span` carrying
`data-mx-spoiler` is drawn as a block of `TextViewStyle::spoiler` over the
exact width of its text, with the glyphs, any link or mark color and any
underline or strikethrough over it made invisible. The block is layered after
the marks combine, so a link around or inside it doesn't show through, and a
host's foreground colors leave it transparent; the link's hitbox and click
still work, which is how an app reveals it. Only text is covered: an image
inside the span still shows. A `span` carrying `data-mention` is drawn as a
pill: its text laid out as its own box, as inline code is but in body type,
with `TextViewStyle::mention_style`'s background, radius and text color; a
link around it keeps its hitbox but neither its color nor its underline,
and one inside a spoiler is covered text, not a pill. A `data-mention` of
`you` draws in `mention_style` refined by `own_mention_style`. A link
inside a `span` carrying `data-name` keeps its hitbox but draws in
`TextViewStyle`'s foreground, with no underline.

It lives in `vendor/gpui-pre`, `vendor/gpui-pre-apple`, `vendor/gpui-pre-wgpu`
and `vendor/gpui-base` (gpui-component's foundation crate), applied with
`[patch.crates-io]`, and is reviewed in the same PRs as the code using it.
Upstreaming is not a goal. Each crate is vendored unmodified first and Loaf's
changes come after, so the patch is the diff of `vendor/<crate>` since its
unmodified commit. Snapshots move only when gpui-component moves, all vendored
crates together, by re-vendoring and replaying that diff, gated on the patch
tests. The DirectX renderer (Windows) gets the same primitive as part of the
calls feature.

The vendored crates' own test targets cannot build outside Zed's monorepo
(they read its assets and dev-dependencies), so the fork's tests live in a
workspace crate of ours, `crates/gpui-fork-tests`: the text-system tests
(emoji against each text system; on Linux weights, the system UI font and
fontconfig's rendering), gpui-base's spoiler cover, frame validation and naga validation of the shaders
the wgpu renderer compiles, ported from the PoC's `tests/patch.rs`, and, on
macOS, colour-bar frames drawn by both renderers. The PoC's measurement
scripts stay in the PoC.

A build with the `frame-telemetry` feature links GPUI's profiler, which times
every frame and task, so normal builds leave it out. With `loaf::frames` at
debug in `RUST_LOG` (`mise run desktop:frames`), it logs one line per window
every 5 s while the window draws: frames drawn and presented, draw and present
times, invalidations, the refresh interval and skipped requests by reason.

## 4. iOS

**`loaf-ffi`** is UniFFI over `loaf-core`, with no logic of its own.
Commands become `async throws`; area errors become Swift error enums. Core
handles are exported as they are: UniFFI objects are shared `Arc`s, so the
core's handles take `&self`, and one used after its state ended throws the
same error it returns in Rust.
Subscriptions are `subscribe(listener) -> TaskHandle`, the listener a Swift
callback interface receiving values or `VectorDiff`s; dropping the handle
unsubscribes. It builds static libraries for `aarch64-apple-ios` and
`aarch64-apple-ios-sim`, packaged with the generated Swift as the local Swift
package `LoafCore`.

**`ios/`**, generated from `project.yml` (`mise run ios:project`), uses these
identifiers: app `moe.loaf.chat.ios`, extension
`moe.loaf.chat.ios.notify`, App Group `group.moe.loaf.chat`, team
`6W2A5N37N3`. Entitlements: push, the App Group, a shared keychain group, and
notification filtering.

**Swift:** `Stores/` holds `@MainActor` `@Observable` classes that own
`TaskHandle`s; they are the only Swift that talks to `LoafCore`. `UI/` holds
Loaf's tokens and components. `Features/<name>/` holds SwiftUI views,
mirroring the desktop's features.

**Calls** run through the core's livekit on iOS too, so call state has one
source of truth. Swift owns only the CallKit and `AVAudioSession` glue, driven
through `CallSystem`.

**Notification Service Extension.** It links `LoafCore` but starts only the
notification entry point, `notification(room_id, event_id)`. The Matrix
adapter opens the shared store through `NotificationClient` under the cross-process lock,
fetches and decrypts the event (syncing for missing room keys if needed),
judges it with the same push-rule evaluator as the app, and returns
`Show { title, body, thread, route }` or `Drop` (the filtering entitlement).
What it shows without the room key or after a failed fetch is the
notifications spec's to set. The extension's memory limit is about 24 MB, so this entry point
starts none of the app's services, and its peak memory is tested.

The push gateway URL is a build setting, `LOAF_PUSH_GATEWAY`.

## 5. Platform ports

Ports are defined in `loaf-core::ports` and handed to `Core::start` as
`Arc<dyn Trait + Send + Sync>`. Each is a small async trait in the core's own
types, added only when the feature needing it is ported. matrix-sdk and
livekit are not behind ports: the core uses them directly and maps their
types and errors into its own at the boundary, so no SDK type reaches a
shell.

| Trait | Calls | Arrives with |
|---|---|---|
| `SecretStore` | `get`, `set`, `delete` | sign-in |
| `AuthBrowser` | `redirect_uri()`, `authenticate(url) -> Result<Url, AuthBrowserError>` | sign-in |
| `SettingsStore` | `read() -> Option<AppSettings>`, `write(&AppSettings)`, whole or not at all | settings |
| `Notifications` | `permission() -> Granted / Denied / NotApplicable`, `show(Notice)`, `withdraw(room)`, `open_settings()` | notifications |
| `Sound` | `chime()` | notifications |
| `PushRegistration` | `register() -> Option<PushToken>`, `unregister()` | iOS push |
| `CallSystem` | `report_incoming`, `report_connected`, `report_ended`, `set_audio_route` | calls |
| `Updater` | `check()`, `apply(update)` | desktop updates |

- **The core decides; adapters execute.** No policy lives in an adapter. `Notice`
  is finished text and a route.
- **Answers come back as commands:** a notification tap is `core.open(route)`,
  a CallKit answer `core.calls().answer(id)`, a new push token
  `core.push().token_changed(token)`. Adapters never call into the core.
- **Differences are values:** Linux has no notification permission, so
  `permission()` is `NotApplicable` and settings hide that line.
- **Settings** are the app's, kept on the device apart from any account, so
  signing out leaves them. `core.settings()` reads them at start (an
  unreadable store starts from nothing picked and reports why), keeps each
  change through `SettingsStore` before showing it, and publishes them as an
  `eyeball` value. A change edits the settings as kept, so picking one
  setting leaves the others. The desktop keeps them in `settings.json` in the data
  folder, written to a temp file and renamed over.
  Core logic has no `#[cfg]` for a platform.
- **Failures are typed, never fatal.** A failed `show` is logged. A failed
  `SecretStore::set` fails sign-in rather than leave a session that cannot be
  restored.
- Swift implements them as UniFFI foreign traits
  (`#[uniffi::export(with_foreign)]`); desktop in `loaf-desktop/platform/`.
- `loaf-core` has a test double for every port, and tests Matrix behaviour
  on matrix-sdk's `MatrixMockServer`, so every decision is tested headless.

## 6. Errors and tests

**Errors and logs.** SDK errors are mapped into area enums in the core, in
one place per area.
Every crate denies `clippy::unwrap_used`, `expect_used`, `panic` and
`indexing_slicing` outside tests; UniFFI turns a panic that escapes into an
error rather than a Swift crash. Logging is `tracing`, a span per area, to
rotating files in the data directory. Message bodies, tokens and keys are never
logged, and a test checks it.

**Tests.** Two kinds, kept apart by where they live
([rust-style.md](../../rust-style.md#tests)): unit tests at the bottom of the
module they check, and integration tests in each crate's
`tests/integration/`, which see only the crate's public API.

1. Core unit tests: pure logic, controllable time. Core integration tests:
   the real core against the port fakes (the `test-support` feature) and a
   mock homeserver.
2. Behaviour tests: each feature's spec states its rules, and its plan
   covers every rule with tests written for the new code.
3. Desktop unit tests on GPUI's `TestAppContext`; desktop integration
   tests open the app's real window on a real core and read the screen by
   its debug labels.
4. iOS: XCTest over stores and bindings; the extension tested with a peak
   memory assertion.

**CI** (GitHub Actions). Every step is a mise task; the workflow calls only
`mise run` and holds wiring and secrets. Every PR: `cargo fmt --check`,
`cargo clippy -D warnings`, all tests, `cargo deny` (licences compatible with AGPL-3.0,
advisories, no duplicate SDK versions), and **rust-doctor** over `crates/`
(not `vendor/`). rust-doctor's version is pinned in `mise.toml`. Its gate: no
new findings in changed files (`--diff`), and the workspace score never drops;
the score after slice one is the floor, raised as it improves. Each
suppression carries its reason on the same line. Its SARIF is uploaded for
inline PR annotations. Advisories are left to `cargo deny` so a CVE fails CI
once.

One job, on Linux: all of the above and the desktop build. No macOS or
Windows runners. Cargo's registry and target directory are cached, so a PR
rebuilds only what it touched.

## Order of work

Each feature gets its own spec, plan and PR.

1. **Sign-in and session** (section 2), on the scaffolded workspace, in four
   steps, each its own spec, plan and PR:
   1. **Core:** the session area in `loaf-core` over matrix-sdk, and the
      `SecretStore` and `AuthBrowser` ports with their test doubles.
   2. **Desktop:** the sign-in screens and the desktop `SecretStore` and
      `AuthBrowser`.
   3. **iOS:** `loaf-ffi`, the iOS project, the sign-in screens and the Swift
      `SecretStore` and `AuthBrowser`.
   4. **CI:** the rest of the CI above.
2. **Sync and the room list:** spaces, channels, unread state.
3. Then, each specced in turn: timeline; E2EE and verification;
   media; notifications and iOS push; calls (with the Windows video port);
   window chrome; desktop updates; releases.

## Out of scope

| | Why |
|---|---|
| Android | Dropped |
| Reading the Dart app's data | No migrations |
