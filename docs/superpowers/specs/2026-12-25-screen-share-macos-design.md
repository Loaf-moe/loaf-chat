# Sharing your screen in a call, on macOS

Date: 2026-12-25
Status: draft; the parts under "What the user sees" wait for the wires
Stacked on: `claude/voice-video-efe75e` (PR 51)
Wires: asked of the Loaf Design System session 2026-12-25 (brief:
`design-system-brief-screenshare-macos.md` in the shared notes folder);
not published yet
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10505316176
Builds on: [video in a call](2026-12-24-voice-video-design.md)

## Why

A person in a call can see other people's screen shares and can't send
one. This slice lets someone on a Mac share a screen, a window or an app
into the call, change what is shared, and stop. Chris: "The next agent add
screenshare on macos."

## Goals

- A person in a call on macOS shares a screen, a window or an app, picked
  in macOS's own picker; the others receive it, in encrypted calls too.
- The share's sound is sent with it.
- The person changes what is shared without stopping, and stops.
- The sharer sees their own share as they see anyone's.

## Non-goals

- Sharing from Linux or Windows.
- A picker Loaf draws, thumbnails, or the name of what is shared.
- A choice about the share's sound, resolution, frame rate or codec.
- macOS versions before the current one (Chris, 2026-12-25: "We're on
  macos 26 my dude. I don't care. Just use the latest API.").
- Anything the wires don't draw.

## Anti-goals

- A share that is captured while the app says it is off.
- A message when the person ended the share themself, by any route.
- A per-frame copy or conversion that isn't needed. The ones that stay
  are under "Copies per frame".
- `unsafe` in Loaf's workspace crates: the ScreenCaptureKit calls live in
  the `Loaf-moe/rust-sdks` fork behind safe methods, beside the camera's.
- A timer, retry or queue of ours over one LiveKit or ScreenCaptureKit
  runs.
- A LiveKit, GPUI or ScreenCaptureKit type in core's public API.

## Constraints

- `CLAUDE.md`'s design rules, `docs/rust-style.md`, the workspace lints.
- `livekit` 0.15.0 with the fork's `libwebrtc` and `webrtc-sys`. No new
  C++, Objective-C or Swift.
- Only what the wires show is built.

## What sharing takes

Read in source and run 2026-12-25; the inventory in full is
`screenshare-macos-findings.md` in the shared notes folder.

### What is already there

- Receiving: `PictureKind::Screen`, the stage (`VideoGrid::stage`), a
  share's own sound level, `TrackSource::Screenshare` and
  `ScreenshareAudio` in the adapter.
- `livekit` 0.15.0: `publish_track` with `TrackSource::Screenshare` picks
  its screen-share presets (up to 1920 by 1080 at 30 frames a second, one
  extra simulcast layer, resolution kept before frame rate). A share's
  sound is an ordinary audio track fed by `NativeAudioSource`, published
  as `TrackSource::ScreenshareAudio`.
- macOS, ScreenCaptureKit: `SCContentSharingPicker` (the system's picker
  and its menu-bar item, from which the person stops or changes the
  share), `SCStream` (pixel buffers in the format asked for, a frame only
  when the content changed, scaled by the system to the size asked for,
  the cursor drawn in), and the content's sound with this app's own sound
  left out.
- The fork's camera capture (`libwebrtc::camera_capture`): a pixel buffer
  handed to WebRTC and to GPUI uncopied. The share follows its shape.
- `objc2-screen-capture-kit` 0.3.2, in the objc2 family the fork builds
  on.

### What was run

A throwaway app with its own bundle id, on macOS 27.0.1:

- The system picker, then a stream on what was picked, gives frames with
  Screen Recording not granted. Nothing asks for permission, so there is
  no refused state.
- Frames arrive as NV12 full range, IOSurface-backed, at the content's
  pixel size (4112 by 2580 for a window on a Retina screen).
- Sound arrives as 48 kHz, 2 channels, 32-bit float, not interleaved, 20
  ms a buffer.

Not run: stopping from the menu bar, a shared window closing, and
changing the content. Each is run in the fork's throwaway window before
the adapter is written (see "Order of the work").

### What is missing

- Capture of what the picker gave, and its reports.
- The share's state, controls and failures in core and the port.
- The control, the failure messages, and the sharer's own share drawn.

## Approaches

### Capture

1. **ScreenCaptureKit in the fork (picked by Chris, 2026-12-25).** Rust
   over `objc2-screen-capture-kit`, beside the camera capture. The pixel
   buffer goes to WebRTC and to the screen as it is. It also gives the
   system picker, the sound and a report of why a share stopped.
2. **WebRTC's `DesktopCapturer`**, already bound in the fork. It copies
   each frame to BGRA memory and we convert it to I420: two passes over a
   full screen per frame, polled by a timer of ours, with no sound and
   two error values.

### Picker

1. **The system's (picked by Chris, 2026-12-25).** Screen, window or app;
   no permission; macOS's menu-bar item stops and changes the share.
2. **One Loaf draws**: wires, thumbnails, and the Screen Recording
   permission.

### Stopping a share: unpublish or mute

1. **The share's tracks are unpublished (this doc's call).** Each share is
   a new publication. Other clients show a share for as long as its track
   is published, so a muted share track would leave an empty share on
   their screens.
2. **Muted and kept**, as the camera's track is.

## Copies per frame

| Path | Copies and conversions |
|---|---|
| The share to the encoder | none of ours. The system scales the content to the size asked for on the GPU. A software encoder (VP8) converts the pixel buffer to I420 once, inside WebRTC |
| The share to the sharer's own screen | none: the same pixel buffer is drawn |
| The share's sound | one pass per 20 ms buffer: 32-bit float in two planes to interleaved 16-bit, the only form `NativeAudioSource` takes |
| A screen that isn't changing | nothing: the system sends no frame |

## What the user sees

Decided by Chris 2026-12-25. Where the control sits, its look, the words
and the sharer's own share on the stage are the Loaf Design System
session's; this section is completed from the published wires.

- **Sharing** is started by the person, in a call. macOS's picker opens;
  they pick a screen, a window or an app.
- **Closing the picker without picking** leaves the share off. Nothing
  failed, so nothing is said.
- **The share's sound** is always sent.
- **The sharer sees their own share** "like anyone else's": on the stage,
  by the video wires' rules.
- **Changing what is shared** is possible while sharing.
- **Camera and share together** are allowed.
- **The cursor** shows in the share.
- **Ending**: "It just ends. Any action the user takes to end a share
  should gracefully end it - leaving, stopping it through macos, etc."
  The control, macOS's menu-bar item, closing the shared window and
  leaving the call each end the share with no message.
- **A share that fails** while the call goes on says what failed and why,
  in one sentence; the call continues.

## The capture code in the rust-sdks fork

On the fork's branch, beside the camera capture, Rust only: the module
`libwebrtc::screen_capture` (macOS only), reached as
`livekit::webrtc::screen_capture`.

- `ScreenCapture::pick(on_event)` shows the system picker and captures
  what the person picks. Dropping it stops the capture and closes the
  picker's menu-bar item.
- `ScreenCapture::pick_again()` shows the picker for the running capture;
  what is picked replaces the content, the capture going on.
- A pick made from macOS's menu-bar item replaces the content the same
  way.
- `on_event` gets:
  - `ShareEvent::Started` once, when the first pick's capture runs;
  - `ShareEvent::Frame(CapturedFrame)` for each frame, the camera's type:
    a `libwebrtc` native buffer wrapping the pixel buffer, and the
    retained `CVPixelBuffer`;
  - `ShareEvent::Sound(CapturedSound)` for each buffer of sound, as
    interleaved 16-bit samples with their rate and channel count;
  - `ShareEvent::Ended(ShareEnd)` once, after which nothing more comes.
- `ShareEnd` is `NotPicked` (the picker was closed before a first pick),
  `ByPerson` (stopped from macOS: `SCStreamErrorUserStopped`),
  `ContentGone` (what was shared no longer exists, if ScreenCaptureKit
  reports it apart; found in the throwaway run), or `Failed` with the
  step (`Pick`, `Start`, `Capture`), ScreenCaptureKit's domain, code and
  text.
- The capture asks for NV12 full range, the cursor shown, the content's
  sound without this process's own, at most 30 frames a second, and the
  content's pixel size scaled down to fit 1920 by 1080 with its shape
  kept. A new pick sets the size again.
- The bindings it adds: `objc2-screen-capture-kit`, and the
  `objc2-core-media` features the sound needs.
- The pinned commit in `Cargo.toml` moves; pushing the fork's branch is
  asked of Chris.

## Core

### The API

```rust
impl Calls {
    /// Starts sharing this device's screen in the account's call: the
    /// person is asked what to share.
    pub fn share_screen(&self);
    /// Asks the person again what to share, the share going on.
    pub fn share_something_else(&self);
    /// Stops sharing.
    pub fn stop_sharing(&self);
    /// Each time the share couldn't be started or stopped being sent
    /// without the person ending it, with the reason, as it happens.
    pub fn share_failures(&self) -> ShareFailures;
}

/// This device's screen share in the call.
pub enum ShareState {
    Off,
    /// Asked for; the person is picking, or it isn't sent yet.
    Starting,
    On,
}
```

- `Call` gains `share: ShareState` and `unshared: Option<NotShared>`, why
  the share last failed in this call; it is cleared when a share is
  started again.
- `ShareFailures` is `Reports<NotShared>`, as the camera's failures are.
- This device's share is a `Picture` of `PictureKind::Screen` with
  `PictureSender::ThisDevice` in `pictures()`. For the account's own
  person this device's share, while on, is their screen picture, as this
  device's camera is their camera picture.
- Sharing with no call does nothing: the control exists in a call only.
- Whether this device can share at all is the engine's to say
  (`MediaEngine::screen_sharing() -> ScreenSharing`, `Available` or
  `Unavailable`), read by the app for the control. Its shape follows what
  the wires draw for Linux (absent or disabled).

### Errors

Why this device's screen isn't shared is its own type, `NotShared`. None
ends the call:

| Variant | When |
|---|---|
| `Capture(ShareError)` | the screen isn't captured, for the reason held |
| `BackendUnreachable { host }` | the backend gave no answer when it was sent the share |
| `ShareNotSent { host, text }` | the backend refused a published track, whole |
| `ShareNotSentAgain { host }` | after a reconnect the backend no longer has the share |
| `Backend(CallError)` | the own backend isn't connected, for the reason held |

`ShareError` says why the screen isn't captured:

| Variant | When |
|---|---|
| `Failed { step, domain, code, text }` | the system failed it at `ShareStep::{Pick, Start, Capture}`, with the system's domain, code and text |
| `CaptureStopped { text }` | what captures it stopped without the system failing it |

A share the person ended (the picker closed, stopped from macOS, the
shared content gone) is no error: the share is `Off` and nothing is
reported.

### In a call

- The share is published on the homeserver's own backend, where the
  microphone and camera are; in an encrypted call only after the first
  key was sent.
- `Starting` covers the picker, the capture starting and the tracks being
  published. A share asked for while the own backend is being connected
  to for the first time waits as `Starting`, as the camera does, and is
  `Off` with `NotShared::Backend` if that connection fails; asked for
  while that backend is down, it fails at once.
- Starting publishes two tracks, the picture and the sound. If the sound's
  track isn't taken the share fails whole: both are unpublished and the
  capture stops (this doc's call: Chris said the sound is always sent, so
  a share without it isn't offered).
- Stopping unpublishes both tracks and stops the capture, so macOS's
  sharing item goes.
- Changing the content keeps the tracks; the picture's size may change.
- Leaving the call stops the share, and so does the call ending by
  itself. An answer to a start that comes after the share was stopped is
  dropped, and a capture that started meanwhile is stopped.
- While a connection reconnects the share's state is kept and capture
  goes on; when the room is connected again the adapter reads whether
  both tracks are still published and reports `ShareNotSentAgain` if not,
  as it does for the camera.
- Published with the SDK's defaults for a screen share: VP8, its share
  presets, one extra simulcast layer.
- The sharer's own share is drawn from the captured pixel buffer; it is
  never received back. Capture goes on while nothing draws it.
- Each share is a new picture: stopping ends its picture and clears its
  last frame.

### The port

```rust
pub trait MediaEngine {
    // as today, and:
    /// Whether this machine's screen can be shared.
    fn screen_sharing(&self) -> ScreenSharing;
}

pub trait MediaConnection {
    // as today, and:
    /// Asks the person what to share, then captures and sends it; how it
    /// went comes as `ShareSent`, `ShareNotSent` or `ShareEnded`.
    fn start_share(&mut self);
    /// Asks the person again what to share, the share going on.
    fn pick_share_again(&mut self);
    /// Stops capturing and sending the share.
    fn stop_share(&mut self);
}

pub enum MediaEvent {
    // as today, and:
    ShareSent,
    ShareNotSent(ShareUnsent),
    /// The person ended the share outside the app, or picked nothing.
    ShareEnded,
}
```

`ShareUnsent` is `Share(ShareError)`, `Unreachable`, `NotTaken { message
}` and `NotSentAgain`, as `CameraUnsent` is. The fake engine gains
scripted share answers and a record of the share being started, picked
again and stopped.

## Desktop

- `platform/screen_capture.rs` (macOS): one type over the fork's capture,
  as `platform/camera/macos.rs` is: a frame sends itself to a video
  source and gives its surface; `ShareEnd` and the fork's failure become
  `ShareError` or "the person ended it" through `From`.
- `platform/media_engine/share.rs`: the share's two tracks and its
  switch. Frames go to the track's `NativeVideoSource` and to the share's
  `VideoFeed`; sound goes to a `NativeAudioSource` (48 kHz, 2 channels).
  The share is in `Pictures` as this device's screen while it is on.
- On Linux `screen_sharing()` is `Unavailable` and `start_share` is never
  reached.
- `ui/` and `features/shell/`: the share control and whatever else the
  wires draw, from the call's `share`, `share_failures()` and
  `pictures()`.
- `messages.rs`: every new word, and one sentence per `NotShared` and
  `ShareError`, naming what failed and the cause ("macOS stopped the
  screen share: <text> (<domain> <code>).", "<host> didn't take the
  screen share: <text>.", "<host> has no screen share from this device
  after reconnecting.", "Can't reach <host>."); the wires' words where
  they give them.
- No `Info.plist` change: nothing asks for permission.

## Tests

- **Core, on `MatrixMockServer` with `FakeMediaEngine`:** sharing starts
  the share on the own backend, and in an encrypted call only after the
  key went out; stopping stops it; `ShareEnded` leaves the share off with
  no failure and no event; each `ShareUnsent` leaves the call connected,
  the share off, the reason in `unshared` and one event on
  `share_failures()`; the same failure twice is two events; a share that
  is off takes no failure; asked for while the own backend is down it
  fails each time, and one waiting for that backend is off when the
  connection fails; picking again reaches the engine only while the share
  is on; leaving stops the share; a connection that drops and comes back
  keeps it; this device's share is the account's screen picture, marked
  `ThisDevice`; camera and share are on together.
- **Desktop, adapter:** the share's switch (stopped before its capture
  started, it is not published); each fork `ShareEnd` as "ended by the
  person" or its `ShareError`; a failure with no variant keeps its step,
  domain, code and text; the sound's samples from float planes to
  interleaved 16-bit (in the fork).
- **Desktop, `TestAppContext`, fake engine:** the control's states; each
  failure shows its message and leaves the control off, the same one
  twice included; a share the person ended shows nothing; the own share
  takes the stage; whatever else the wires draw.
- **By running the app:** a real call with a second client: Chris's share
  is seen and heard on the other side; a window, a screen and an app;
  changing the content from the app and from the menu bar; stopping by
  each route (the control, the menu bar, closing the window, leaving); an
  encrypted room; camera and share together. Screenshots of each wire
  state. Which room and when is Chris's call.

## Order of the work

One plan. First the fork: the capture, shown in a throwaway window and
pushed to a video source, which settles what ScreenCaptureKit reports
when the share is stopped from the menu bar and when a shared window
closes, and that changing the content keeps the stream. If any differs
from this doc, the doc is corrected and Chris told. Then core against the
fake engine, the adapter, a real call, and last the control and messages
from the published wires.

## Left to the builder

- Module layout and private names.
- How the fake engine is scripted.

## Calls made while writing this

Marked so Chris can overrule them:

- A stopped share's tracks are unpublished; each share is a new
  publication.
- The share is captured scaled to fit 1920 by 1080 at up to 30 frames a
  second, LiveKit's largest share preset: a Retina screen's full size
  (4112 by 2580 here) would be encoded in software by VP8.
- A share whose sound track isn't taken fails whole.
- A share the person ended by any route, a closed picker included, is not
  an error and reports nothing.
- Capture goes on while the sharer's own pane doesn't draw the share.
- This device's own share, while on, is the account's screen picture.
- VP8 with LiveKit's share presets, the SDK's defaults.
- A share asked for while the own backend is down fails at once; it waits
  only while that backend's first connection is under way.
- Whether this machine can share is asked of the engine, so Linux needs
  no error for it.
