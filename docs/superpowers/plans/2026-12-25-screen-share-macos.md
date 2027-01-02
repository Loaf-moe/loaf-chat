# Screen sharing on macOS Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task (native, Chris 2026-12-25: "write the plan and start building"). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person in a call on macOS shares a screen, window or app with its sound, changes it, sets its resolution and frame rate, and stops.

**Architecture:** ScreenCaptureKit capture lives in the `Loaf-moe/rust-sdks` fork (`libwebrtc::screen_capture`) behind safe methods and hands out the camera's `CapturedFrame`. Core carries the share's state, commands and failures as it carries the camera's; the desktop adapter publishes two tracks (H.264 picture, sound) and feeds them; the shell draws the controls row, the share control, the share settings panel and the banners from the wires.

**Tech Stack:** Rust; `objc2-screen-capture-kit` 0.3.2 (fork only); `livekit` 0.15.0; GPUI; `FakeMediaEngine`, `MatrixMockServer`, `TestAppContext`.

**Spec:** `docs/superpowers/specs/2026-12-25-screen-share-macos-design.md`

## Global Constraints

- No `unsafe`, no C++/Objective-C/Swift in the workspace; the fork's `unsafe` stays behind safe methods.
- No LiveKit, GPUI or ScreenCaptureKit type in core's public API.
- Every user-visible word is in `messages.rs`; no emoji; one short sentence per error naming what failed and why.
- Features draw with `ui/` components only. Only what the wires show is built (canvas 1798196955-b45a, design system 1798196890-e346; read the specs through the `loaf-design` skill before Task 6).
- "Source" is never scaled. Resolutions 720p, 1080p, 1440p, source (start 1080p); frame rates 15, 30, 60 (start 30).
- No test of a constant. A test asserts on output.
- Lints: no float arithmetic, no `as`, no unwrap/expect/panic outside tests.
- Git: no push without Chris. Commits end with the Co-Authored-By line.
- Tests: `mise exec -- /Users/faore/.local/share/mise/installs/cargo-cargo-nextest/0.9.152/bin/cargo-nextest nextest run --workspace --locked`; single tests with `-E 'test(name)'`.

## Review Focus

- The share stopped (control, leaving, `ShareEnded`) while its picker is still open or its publish is in flight: nothing stays captured or published. Tests in Tasks 3 and 5.
- A second "share screen" press while `Starting`: one picker, one share. Test in Task 3.
- Resolution or frame rate changed while no share runs: kept, applied to the next share. Test in Task 3.
- The connection dropping mid-share and coming back without the share's tracks: the share is off with `ShareNotSentAgain`. Tests in Tasks 3 and 5.
- A capture failure while the panel is open: the panel closes, the banner shows, the control is off. Test in Task 7.

---

### Task 1: The capture in the fork

Repo: `~/code/rust-sdks`, branch `loaf/video-capture` (new commits on top of `bff4dc9b`; never pushed without Chris).

**Files:**
- Create: `libwebrtc/src/screen_capture.rs`
- Modify: `libwebrtc/src/lib.rs` (module, macOS only), `libwebrtc/Cargo.toml` (`objc2-screen-capture-kit`, `objc2-core-media` audio features), `libwebrtc/src/camera_capture.rs` (make `CapturedFrame`'s constructor reachable from `screen_capture`)
- Create (throwaway, not committed): an example window that draws nothing and logs events

**Interfaces — Produces:**
```rust
pub struct ScreenCapture; // Send; Drop stops the stream and deactivates the picker
impl ScreenCapture {
    /// Shows the system picker; captures what is picked within `limits`.
    pub fn pick(limits: CaptureLimits, on_event: impl Fn(ShareEvent) + Send + Sync + 'static) -> Self;
    /// Shows the picker for the running capture.
    pub fn pick_again(&self);
    /// Captures within `limits` from here on.
    pub fn set_limits(&self, limits: CaptureLimits);
}
pub struct CaptureLimits { pub max_height: Option<u32>, pub frames_a_second: u32 }
pub enum ShareEvent { Started, Frame(CapturedFrame), Sound(CapturedSound), Ended(ShareEnd) }
pub struct CapturedSound { pub samples: Vec<i16>, pub sample_rate: u32, pub channels: u32 }
pub enum ShareEnd { NotPicked, ByPerson, Failed { step: ShareStep, domain: String, code: isize, message: String } }
pub enum ShareStep { Pick, Start, Capture }
/// Interleaves planar 32-bit float samples as 16-bit.
pub fn interleaved_i16(planes: &[&[f32]]) -> Vec<i16>;
/// The size `content` is captured at under `max_height`: its own when it fits, else scaled to that height, shape kept, even numbers.
pub fn captured_size(content: (u32, u32), max_height: Option<u32>) -> (u32, u32);
```

- [ ] Tests first (`screen_capture::tests`): `interleaved_i16` (two planes interleave; 1.0 and -1.0 clamp to `i16::MAX`/`MIN`; uneven planes stop at the shorter); `captured_size` ((4112,2580) under 1080 → (1722,1080) rounded to even; (1280,720) under 1080 unchanged; `None` unchanged); an `NSError` with `SCStreamErrorUserStopped` is `ByPerson`, any other keeps domain, code, text.
- [ ] Implement over `SCContentSharingPicker` (observer object via `define_class!`), `SCStream` with a screen and an audio output on one serial queue, `SCStreamDelegate::didStopWithError`. Configuration: `420f`, `showsCursor`, `capturesAudio`, `excludesCurrentProcessAudio`, `minimumFrameInterval`, size from `captured_size(filter.contentRect × pointPixelScale, …)`. A later `didUpdateWithFilter` and `set_limits` call `updateContentFilter` / `updateConfiguration`. Frames whose status isn't complete are skipped.
- [ ] Throwaway run (with Chris or computer use at the picker): log what arrives when the share is stopped from the menu bar, when the shared window closes, when content is changed from the app and from the menu bar, and after `set_limits`. Read `VTCopyVideoEncoderList`-free: publish a 4112×2580 H.264 track in the app's real-call step instead (Task 5) to see whether VideoToolbox or the fallback encodes it.
- [ ] Add `ShareEnd::ContentGone` only if ScreenCaptureKit reports a closed window apart from `ByPerson`/failure; correct the spec either way.
- [ ] `cargo test -p libwebrtc screen_capture`, `cargo clippy -p libwebrtc`; commit in the fork; point the app's `[patch.crates-io]` at the new commit (local path override in `.cargo/config.toml` is not committed; the rev is, once Chris has pushed the fork).

### Task 2: Core types, settings and the port

**Files:**
- Create: `crates/loaf-core/src/calls/share.rs`
- Modify: `calls.rs` (exports, `Call` fields, `Calls` methods), `calls/settings.rs`, `ports/media_engine.rs`, `fakes.rs`

**Interfaces — Produces:**
```rust
// calls/share.rs
pub enum ShareState { Off, Starting, On }            // Default Off
pub enum ShareResolution { P720, P1080, P1440, Source } // Default P1080
pub enum ShareFrameRate { Fps15, Fps30, Fps60 }         // Default Fps30
pub struct ShareQuality { pub resolution: ShareResolution, pub frame_rate: ShareFrameRate }
pub enum ScreenSharing { Available, Unavailable }
pub enum ShareStep { Pick, Start, Capture }
pub enum ShareError { Failed { step: ShareStep, domain: String, code: String, text: String }, CaptureStopped { text: String } }
pub enum NotShared { Backend(CallError), Capture(ShareError), BackendUnreachable { host }, ShareNotSent { host, text }, ShareNotSentAgain { host } }
impl NotShared { pub(crate) fn from_unsent(unsent: ShareUnsent, host: &str) -> Self }
pub type ShareFailures = Reports<NotShared>;
// ports
pub enum ShareUnsent { Share(ShareError), Unreachable, NotTaken { message: String }, NotSentAgain } // From<ShareError>
MediaEngine: fn screen_sharing(&self) -> ScreenSharing; fn set_share_quality(&self, quality: ShareQuality);
MediaConnection: fn start_share(&mut self); fn pick_share_again(&mut self); fn stop_share(&mut self);
MediaEvent: ShareSent, ShareNotSent(ShareUnsent), ShareEnded
// settings
CallSettings { .., pub share: ShareQuality }  // kept as "share_resolution"/"share_frame_rate" strings, absent → defaults
// fakes
FakeMediaEngine: refuse_share(impl Into<ShareUnsent>), allow_share(), hold_share_answers(), share_quality() -> ShareQuality, set_screen_sharing(ScreenSharing)
pub enum ShareCall { Start, PickAgain, Stop }; connection record gains share_calls
```

- [ ] Tests: settings kept before shares load with 1080p and 30; a chosen resolution and frame rate survive a round trip; `NotShared::from_unsent` names the host for each `ShareUnsent`.
- [ ] Implement; fake `start_share` answers `ShareSent` or `ShareNotSent(refusal)` unless held. Commit.

### Task 3: The share in a call (core)

**Files:**
- Modify: `calls/connections.rs`, `calls/active.rs`, `calls.rs`; tests beside the camera's call tests

**Interfaces — Produces:**
```rust
impl Calls {
    pub fn share_screen(&self); pub fn share_something_else(&self); pub fn stop_sharing(&self);
    pub fn share_failures(&self) -> ShareFailures;
    pub fn set_share_resolution(&self, r: ShareResolution); pub fn set_share_frame_rate(&self, f: ShareFrameRate);
    pub fn screen_sharing(&self) -> ScreenSharing;
}
Call { pub share: ShareState, pub unshared: Option<NotShared> }
CallCommand::{ShareScreen, ShareSomethingElse, StopSharing}
```
The connections' `Camera` progress enum becomes `Outgoing { Off, Waiting, Starting, On }`, used by the camera and the share; `From<&Outgoing>` for `CameraState` and `ShareState`.

- [ ] Tests (each named for its behaviour, on `MatrixMockServer` + `FakeMediaEngine`): sharing starts on the own backend; in an encrypted call only after the key went out; a second `share_screen` while starting starts one; stopping stops it and a stop while starting records `Stop`; `ShareEnded` leaves it off with no `unshared` and no failure event; each `ShareUnsent` → call connected, share off, `unshared` set, one event; the same failure twice → two events; a share that is off takes no failure; own backend down → fails each press; waiting for the backend → off when the connection fails; `share_something_else` reaches the engine only while on; leaving stops; reconnect keeps it; resolution/frame rate reach the engine and persist with no share running; camera and share on together; this device's `Screen` picture is `ThisDevice` and is the account's screen picture.
- [ ] Implement, mirroring the camera's functions (`share_screen`, `start_share`, `stop_waiting_share`, `fail_share`, `stop_sharing`); `disconnect` stops the share; `pictures.rs` lets this device's screen win as its camera does. Commit.

### Task 4: The desktop capture wrapper

**Files:**
- Create: `crates/loaf-desktop/src/platform/screen_capture.rs` (macOS), declare in `platform.rs`

**Interfaces — Produces:**
```rust
pub struct ScreenCapture; // wraps the fork's
impl ScreenCapture { pub fn pick(quality: ShareQuality, on_event: impl Fn(Shared) + Send + Sync + 'static) -> Self; pub fn pick_again(&self); pub fn set_quality(&self, quality: ShareQuality); }
pub enum Shared { Started, Frame(CameraFrame), Sound(CapturedSound), EndedByPerson, Failed(ShareError) }
impl From<ShareQuality> for CaptureLimits; impl From<ShareEnd> for Shared (ends) 
```
`CameraFrame` gains `From<CapturedFrame>` so both captures share `send_to` and `surface`.

- [ ] Tests: `NotPicked` and `ByPerson` are `EndedByPerson`; a failure keeps step, domain, code and text; each `ShareResolution` gives its height (`Source` → none) and each `ShareFrameRate` its number.
- [ ] Implement. Commit.

### Task 5: The adapter

**Files:**
- Create: `platform/media_engine/share.rs`
- Modify: `platform/media_engine.rs`, `platform/media_engine/pictures.rs` (`show_own_share`, `hide_own_share`)

**Decisions:**
- Tracks: video `"screen"`, `TrackSource::Screenshare`, `video_codec: VideoCodec::H264`, `video_encoder: VideoToolbox`, `video_encoding: Some(VideoEncoding { max_bitrate: 12_000_000, max_framerate: 60.0 })` (source at 60: 8 Mbit/s × 1.5), simulcast as the SDK computes; audio `"screen-sound"`, `TrackSource::ScreenshareAudio`, `NativeAudioSource` 48 kHz stereo.
- `ShareSwitch` (on/off) guards the in-flight start as `CameraSwitch` does; generic over a test track.
- Start: `ScreenCapture::pick` → on `Started` publish both tracks → `ShareSent`. Publish failure of either → unpublish both, drop capture, `ShareNotSent`. `EndedByPerson` → unpublish, `ShareEnded`. `Failed` → unpublish, `ShareNotSent(Share(error))`.
- Stop: drop capture, `unpublish_track` both, `hide_own_share`.
- After `Reconnected`: both publications present, else `ShareNotSent(NotSentAgain)`.
- Engine: `screen_sharing()` is `Available` on macOS, `Unavailable` elsewhere; quality is a `watch` the running capture follows (`set_quality`).
- Sound: `capture_frame` on the audio source from a task fed by a channel (the callback thread never blocks).

- [ ] Tests: a share turned off before its capture started is not published; `share_unsent` from a `RoomError` (unreachable vs taken in LiveKit's words); the engine off macOS says `Unavailable` (cfg test on Linux).
- [ ] Implement. Commit.
- [ ] Real call (needs Chris, his room and his OK to run the debug app; check `pgrep` for Loaf Chat first): share seen and heard by a second client; H.264 taken by the call server and Element Call; source on the Retina screen (does VideoToolbox take it, or does the fallback); each end route. Record results in the spec; tell Chris the encoder numbers.

### Task 6: `ui/` components

Read the design system specs first (`loaf-design` skill): CallSection, Popover "Share settings panel", VideoGrid.

**Files:**
- Modify: `ui/call_section.rs` (controls row; share control with `ShareControl::{Off, Starting, Sharing, Unavailable}`), `ui/icon.rs` + assets (Lucide `monitor-up`), `ui/video_grid.rs`/`ui/video_tile.rs` (pill text is given by the caller), `ui/popover.rs` users as needed
- Create: `ui/share_settings.rs` (the panel's body: header, two Segmenteds, two Buttons; reports `ShareSettingsEvent::{Resolution(ShareResolution), FrameRate(ShareFrameRate), ShareSomethingElse, Stop}`)

- [ ] Tests (`TestAppContext`): the controls are in a second row in the wires' order; the share control per state (disabled while starting and when unavailable; tooltip per state); the panel shows the chosen resolution and frame rate and reports each press.
- [ ] Implement from the spec's values. Commit.

### Task 7: The shell

**Files:**
- Modify: `features/shell.rs`, `features/shell/call_section.rs`, `features/shell/call_toasts.rs` (banners), `features/shell/video_tile_menu.rs` (own share: header + fill/fit), `features/shell/voice_pane.rs` (pill "your screen"), `messages.rs`
- Create: `features/shell/share_settings_panel.rs` (`OpenPopover::ShareSettings`)

**Copy (`messages.rs`):** "share screen", "share settings", "your screen", "720p", "1080p", "1440p", "source", "15", "30", "60", "share something else", "stop sharing", "screen share didn't start", "screen share stopped"; sentences: "macOS failed the screen capture: {text} ({domain} {code}).", "The screen capture stopped: {text}.", "{host} didn't take the screen share: {text}.", "{host} has no screen share from this device after reconnecting.", "Can't reach {host}.", and the backend's `CallError` sentence as the camera uses it. Title is "stopped" for `ShareStep::Capture`, `CaptureStopped` and `ShareNotSentAgain`, "didn't start" otherwise.

- [ ] Tests (`TestAppContext`, fake engine): the control shares when off and opens share settings while sharing; each resolution and frame rate reaches the engine; "share something else" asks again and closes the panel; "stop sharing" stops; the panel closes when the share ends; each failure shows its banner (title and sentence) and leaves the control off, twice included; a share the person ended shows nothing; the own share is staged with "your screen"; its right-click has fill/fit and no slider; the control is disabled where sharing is unavailable.
- [ ] Implement. Commit.

### Task 8: Finish

- [ ] Spec: status, what the throwaway run and the real call found, the architecture spec's line on screen capture if it has one.
- [ ] `mise run lint`-equivalent and the full suite on macOS; the Linux container suite (the repo's mise task).
- [ ] Screenshots of each wire state in the debug app (after `pgrep`), compared with the boards.
- [ ] One `superpowers:requesting-code-review` over every commit; fix Important and code-shape findings; re-run the gate.
- [ ] Card to Code Review when the PR opens; ask Chris before pushing the fork and the branch; remove `target/` when done.
