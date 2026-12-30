# Sharing your screen in a call, on macOS

Date: 2026-12-25
Status: approved by Chris 2026-12-25
Plan: [screen share on macOS](../plans/2026-12-25-screen-share-macos.md)
Stacked on: `claude/voice-video-efe75e` (PR 51)
Wires: the "Voice channels" page of the Loaf Chat wires canvas
(https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf), version
1798196955-b45a, boards approved by Chris 2026-12-25: ShareStarting,
ShareAlone, ShareOthers, ShareCamera, ShareMenu, ShareSettings,
ShareNotStarted, ShareStopped, ShareRefused, and every Call*, Audio* and
Video* board redrawn with the controls row and the share control, each
light and dark
Component specs: CallSection ("Sharing a screen", the controls row),
Popover ("Share settings panel") and VideoGrid (changed) in the Loaf
design system (https://claude.ai/artifact/VLqWvdRRxLSKTmU7Gy7Bkx),
version 1798196890-e346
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
- The person picks the share's resolution and frame rate.
- The call section's controls sit in their own row, on macOS and Linux.
- The sharer sees their own share as they see anyone's.

## Non-goals

- Sharing from Linux or Windows.
- A picker Loaf draws, thumbnails, or the name of what is shared.
- A choice about the share's sound or codec.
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

Not run yet: stopping from the menu bar, a shared window closing,
changing the content, and a shared window being resized. The capture and
the adapter are written from the documentation; each of these is run with
Chris in the real call before the PR merges. Until then: a closed window
that ScreenCaptureKit reports as anything but `SCStreamErrorUserStopped`
would show "screen share stopped", and a window resized after it was
picked is scaled into the size it had when picked.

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

### Resolution and frame rate

The capture does every value: ScreenCaptureKit scales to any size and
rate, and changes both on a running stream. `livekit` 0.15.0 fixes a
track's bitrate and frame-rate caps when it is published and has no
public way to change them after; its own share presets end at 1920 by
1080, 30 frames a second, 3 Mbit/s.

How a change reaches a running share:

1. **Publish once with the caps of the largest choice (this doc's call)** (60 frames a
   second and that choice's bitrate); the capture's size and rate decide
   what is encoded. A change is applied at once with nothing seen by the
   others but the new picture. A small share may use more bitrate than a
   preset would give it, up to what the connection allows.
2. **Publish again on each change**, with caps for the chosen values.
   The others see the share end and a new one start, and their fill or
   fit and sound level for it start over.

Which encoder:

1. **H.264 through VideoToolbox (Chris, 2026-12-25: "Why would you even
   suggest VP8?").** Hardware, and it reads the pixel buffer with no
   conversion; nearly every machine decodes it in hardware. That the
   call server and Element Call take the share is checked in the real
   call.
2. **VP8, as the camera.** Software: a conversion to I420 and a software
   encode per frame, and not enough for the larger sizes at 60 frames a
   second.

"Source" is the content's own size, never scaled (Chris, 2026-12-25:
"Source means source. If you can't display source don't offer it. If the
limitation is hardware encoder, just fall back to software."):

- Measured 2026-12-25 on an M2 Max under macOS 27: VideoToolbox makes a
  hardware H.264 encoder for a picture up to 4096 pixels on each side
  (4096 by 2560 and 2304 by 4096 are taken; 4098 by 1000, 4112 by 2580
  and 5120 by 2880 get no encoder). The software H.264 in the build
  (OpenH264) stops at the same level, so it is no fallback.
- A picture longer than 4096 pixels on a side is sent as VP8 in software,
  at its own size: libvpx at its realtime setting encoded 5120 by 2880
  at about 80 frames a second on the same machine. It costs a conversion
  to I420 and a software encode for each frame.
- The encoder follows the frames' size. The first frame decides how the
  picture is published; when a new pick or a new resolution moves the
  size across 4096, the picture is unpublished and published again with
  the other encoder, and the others see the share end and start. The
  sound's track stays.
- VP8 takes up to 16383 pixels a side, more than any screen, so "source"
  is always offered.
- That the backend and Element Call take a share in each codec is checked
  in the real call.

Bitrates beyond LiveKit's presets are ours to set: this doc's numbers are
1.5 Mbit/s for 720p, 3 for 1080p, 5 for 1440p and 8 for source at 30
frames a second, 0.6 times that at 15 and 1.5 times at 60.

## Copies per frame

| Path | Copies and conversions |
|---|---|
| The share to the encoder | none: the system scales the content to the size asked for on the GPU, and VideoToolbox encodes the pixel buffer as it is |
| A share longer than 4096 pixels on a side | one conversion to I420 and a software VP8 encode for each frame |
| The share to the sharer's own screen | none: the same pixel buffer is drawn |
| The share's sound | one pass per buffer, read where the system put it: 32-bit float in two planes to interleaved 16-bit, the only form `NativeAudioSource` takes, into a buffer the capture keeps. No allocation per buffer and no queue of ours: each 10 ms goes to the track from the capture's queue, and WebRTC copies it once |
| A screen that isn't changing | nothing: the system sends no frame |

## What the user sees

Decided by Chris 2026-12-25.

- **Sharing** is started by the person, in a call. macOS's picker opens;
  they pick a screen, a window or an app.
- **Closing the picker without picking** leaves the share off. Nothing
  failed, so nothing is said.
- **The share's sound** is always sent, as Opus at up to 128 kbps
  (LiveKit's `MUSIC_HIGH_QUALITY_STEREO`); LiveKit's default for a track
  with no encoding given is 48 kbps.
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

### As the wires draw it

Chris's picks on the boards, as the design system session reported them.
The component specs are the standard for every value.

- **The controls row**: the call section's controls move to their own
  row, on every call board and both systems. "Row one: speaker icon,
  channel name, lock. Row two: mute, camera, share, call settings, leave,
  spread across the card."
- **Share control**: Lucide `monitor-up`. Off: ghost, tooltip "share
  screen", opens macOS's picker. Starting (the picker open): disabled.
  Sharing: the active fill held, tooltip "share settings". "Closing the
  picker without picking returns it to off with no message."
- **While sharing the control opens share settings**; it doesn't stop the
  share (Chris: "clicking the share button again (which brings up the
  share settings). In the share settings you should be able to change
  your stream resolution, what you're sharing and framerate.").
- **Share settings panel**: header "your screen"; resolution as a
  Segmented of 720p, 1080p, 1440p, source, starting at 1080p; frame rate
  as a Segmented of 15, 30, 60, starting at 30; a secondary button "share
  something else", which opens macOS's picker again; a danger button
  "stop sharing". "Changes apply to the running share at once and both
  values are kept for the next share."
- **Your own share**: on the stage like anyone's, its pill "your screen".
  You stay in the column as your avatar, or as your camera tile when the
  camera is on. With two shares the newest takes the stage, your own
  included.
- **Right-click on your own share**: header "your screen" and the fill /
  fit Segmented, no sound slider (Chris: "fit and fill belongs on the
  display of the screenshare. It does not belong with the sharing
  settings.").
- **Banners**, all Danger, 5 seconds, the call going on, the control back
  to off:
  - the capture failed as it started: "screen share didn't start" /
    "macOS failed the screen capture (error -3801)." with the system's
    own code;
  - the capture failed while running: "screen share stopped" / the same
    sentence;
  - the call server didn't take it: "screen share didn't start" / "The
    call server refused the screen share track."
- **No message** when the person ended the share (stop sharing, leaving,
  macOS's menu-bar item, closing the shared window).
- **Linux**: the share control is there, disabled. It has no tooltip (not
  decided, so not drawn). Since
  [sharing your screen on Linux](2026-12-27-screen-share-linux-design.md)
  the control is enabled there.

### As the shell builds it

- The sentence under a capture failure says what macOS was doing, and
  carries the system's text as well as its code: "macOS couldn't show
  the screen picker: <text> (<domain> error <code>).", "macOS couldn't
  start the screen capture: …", "macOS stopped the screen capture: …".
  The wires' sentence has the code alone; `CLAUDE.md` asks for code and
  text.
- The sentences for the backend name the server, as the camera's do:
  "<host> didn't take the screen share: <text>.", "<host> has no screen
  share from this device after reconnecting.", "Can't reach <host>.",
  under "screen share didn't start" (the second under "screen share
  stopped"). The wires' "The call server refused the screen share
  track." is not used: it names no server.
- The share settings panel floats over the profile card, where the call
  settings panel does: the shell holds one `FootPanel` with either's
  content, so opening one takes the other's place, and it closes when
  the share ends.
- `CallControls::new(microphone, camera, share)` takes how the share
  stands, and `.on_share(..)` what its control runs.
- "share something else" closes the panel and opens macOS's picker;
  closing that picker without picking leaves the share as it was.
- Each failure shows for 5 seconds each time it happens, the same one
  twice included, from `Calls::share_failures()`.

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
  - `CaptureEvent::Sized { width, height }` when the first pick's capture
    runs, and again once the stream has taken a new pick or new limits:
    the size in pixels the content is captured at from there on. A
    change the stream doesn't take reports nothing, and the stream goes
    on as it was;
  - `CaptureEvent::Frame(CapturedFrame)` for each frame, the camera's
    type: a `libwebrtc` native buffer wrapping the pixel buffer, and the
    retained `CVPixelBuffer`;
  - `CaptureEvent::Sound(&[i16])` for each 10 ms of sound, the length
    WebRTC takes: interleaved 16-bit samples at `SOUND_RATE` in
    `SOUND_CHANNELS` channels, borrowed from a buffer the capture keeps.
    Sound left over from a system buffer waits for the next;
  - `CaptureEvent::Ended(CaptureEnd)` once; a frame or sound on its way
    as the capture ends can follow it.
- `CaptureEnd` is `NotPicked` (the picker was closed before a first pick),
  `ByPerson` (stopped from macOS: `SCStreamErrorUserStopped`), or
  `Failed` with the
  step (`Pick`, `Start`, `Capture`), ScreenCaptureKit's domain, code and
  text.
- The capture asks for NV12 full range, the cursor shown, the content's
  sound without this process's own, and the frame rate and size it is
  given: `ScreenCapture::set_limits(max_height, frames_a_second)`, where
  no height means the content's own pixel size, unscaled. Under a height
  the content is scaled down to fit with its shape kept, never up, and a new pick or new
  limits set the size again on the running stream
  (`SCStream.updateConfiguration`).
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
    /// `Ended` once the account has been signed out.
    pub fn share_failures(&self) -> Result<ShareFailures, Ended>;
    /// Shares at `resolution`, now and in later shares.
    pub fn set_share_resolution(&self, resolution: ShareResolution);
    /// Shares at `frame_rate`, now and in later shares.
    pub fn set_share_frame_rate(&self, frame_rate: ShareFrameRate);
}

/// The largest picture a share is sent at; smaller content is sent at
/// its own size.
pub enum ShareResolution { P720, P1080, P1440, Source }
/// The most frames a second a share is sent at.
pub enum ShareFrameRate { Fps15, Fps30, Fps60 }

/// This device's screen share in the call.
pub enum ShareState {
    Off,
    /// Asked for; the person is picking, or it isn't sent yet.
    Starting,
    On,
}
```

- `Call` gains `share: ShareState`. `ShareState::Off { unshared }` holds
  how the share last failed in this call, as the camera's `Off { unseen }`
  does; it is `None` when none was started or the person ended the last
  one, and it is gone once a share is started again. In the call's
  connections, the camera and the share are one `Outgoing<Failure>`
  (off with its last failure, waiting, starting, on).
- `ShareFailure` is why (`NotShared`) and how far the share was
  (`during: SharePhase::Starting` or `Running`): core knows whether the share
  was sent when it failed, and the banner's title follows it ("screen
  share stopped" for one that was sent, "didn't start" otherwise).
- `ShareFailures` is `Reports<ShareFailure>`, as the camera's failures
  are.
- A `ShareSent` that arrives for a share already stopped has the
  connection stop that share.
- This device's share is a `Picture` of `PictureKind::Screen` with
  `PictureSender::ThisDevice` in `pictures()`. For the account's own
  person this device's share, while on, is their screen picture, as this
  device's camera is their camera picture.
- `CallSettings` gains the share's resolution and frame rate, kept in the
  same stored value; they start at 1080p and 30.
- Sharing with no call does nothing: the control exists in a call only.
- Whether this device can share at all is the engine's to say
  (`MediaEngine::screen_sharing() -> ScreenSharing`, `Available` or
  `Unavailable`), read by the app for the control, which is disabled
  where it is `Unavailable`.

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
| `CaptureLost` | the capture stopped reporting, and the system failed nothing |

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
- The share's tracks are taken away by what the backend has published
  now, not by the names they were published under: a reconnect that
  restarts the connection publishes them again under new names.
- The newest frame is kept and sent again once the picture is published
  (and published again): the system takes no new frame until the content
  changes, and a frame sent before the track existed reached no one.
- A frame is sent only while the picture is published with the encoder
  that takes its size; otherwise it is kept as the newest and sent once
  the picture is published again, so no encoder is handed a frame it
  refuses.
- While the connection is closed for leaving, the picker and the capture
  are dropped first.
- The connection holds one share state: off, starting (with whether it
  is still wanted) or on. A share that is on owns the task that keeps
  its picture published with the encoder that takes it; stopping lets a
  publish in flight finish, then takes the tracks away.
- The share's sound track has no queue: the capture hands over 10 ms at
  a time as it is heard, and the track takes it on the capture's queue.
- Changing the content keeps the tracks; the picture's size may change.
  A size that moves across 4096 pixels on a side publishes the picture
  again with the other encoder (see "Source" under Approaches); if the
  backend doesn't take it again the share ends with why.
- `ShareError::Unavailable` is a system whose screen isn't captured: the
  control is disabled there, and a start that reaches the adapter anyway
  ends with it. No system Loaf runs on is one since Linux shares.
- Leaving the call stops the share, and so does the call ending by
  itself. An answer to a start that comes after the share was stopped is
  dropped, and a capture that started meanwhile is stopped.
- While a connection reconnects the share's state is kept and capture
  goes on; when the room is connected again the adapter reads whether
  both tracks are still published and reports `ShareNotSentAgain` if not,
  as it does for the camera. A picture that is being published again
  with the other encoder at that moment is not counted as missing.
- How the share is published (codec, bitrate) and how a change of
  resolution or frame rate reaches a running share: see "Resolution and
  frame rate" under Approaches.
- The sharer's own share is drawn from the captured pixel buffer; it is
  never received back. Capture goes on while nothing draws it.
- A share received from someone else is decoded by `loaf-codecs` like
  any received video: `2026-12-27-hardware-video-codecs-design.md`.
- Each share is a new picture: stopping ends its picture and clears its
  last frame.

### The port

```rust
pub trait MediaEngine {
    // as today, and:
    /// Whether this machine's screen can be shared.
    fn screen_sharing(&self) -> ScreenSharing;
    /// Shares at `quality` from here on, in a share under way too.
    fn set_share_quality(&self, quality: ShareQuality);
}

/// How a share is sent.
pub struct ShareQuality { pub resolution: ShareResolution, pub frame_rate: ShareFrameRate }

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
  source and gives its surface; `CaptureEnd` and the fork's failure become
  `ShareError` or "the person ended it" through `From`.
- `platform/media_engine/share.rs`: the share's two tracks and its
  switch. Frames go to the track's `NativeVideoSource` and to the share's
  `VideoFeed`; sound goes to a `NativeAudioSource` (48 kHz, 2 channels).
  The share is in `Pictures` as this device's screen while it is on.
- On Linux `screen_sharing()` was `Unavailable` until
  [Linux shared](2026-12-27-screen-share-linux-design.md).
- `ui/call_section.rs`: the controls row and the share control.
  `ui/popover.rs` or its panel module: the share settings panel, from
  Segmented and Button. `ui/video_grid.rs`: the pill "your screen".
- `features/shell/`: the share control's press (share, or open share
  settings), `share_settings_panel.rs`, the own share's popover (fill /
  fit only), the banners; from the call's `share`, `share_failures()`,
  `settings()` and `pictures()`.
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
  the share off, the reason in `ShareState::Off { unshared }` and one event on
  `share_failures()`; the same failure twice is two events; a share that
  is off takes no failure; asked for while the own backend is down it
  fails each time, and one waiting for that backend is off when the
  connection fails; picking again reaches the engine only while the share
  is on; leaving stops the share; a connection that drops and comes back
  keeps it; this device's share is the account's screen picture, marked
  `ThisDevice`; camera and share are on together.
- **Desktop, adapter:** the share's switch (stopped before its capture
  started, it is not published); each fork `CaptureEnd` as "ended by the
  person" or its `ShareError`; a failure with no variant keeps its step,
  domain, code and text; the sound's samples from float planes to
  interleaved 16-bit (in the fork).
- **Desktop, `TestAppContext`, fake engine:** the control's states; each
  failure shows its message and leaves the control off, the same one
  twice included; a share the person ended shows nothing; the own share
  takes the stage with its pill; the control opens share settings while
  sharing; each resolution and frame rate reaches the engine and is kept
  for the next share; "share something else" asks again; "stop sharing"
  stops; the own share's popover has fill / fit and no slider; the
  control is disabled where sharing is unavailable; the controls row.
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
- A capture failure's sentence carries the system's text beside the
  code the wires show, and the backend's sentences name the server.
- A share whose sound track isn't taken fails whole.
- A share the person ended by any route, a closed picker included, is not
  an error and reports nothing.
- Capture goes on while the sharer's own pane doesn't draw the share.
- This device's own share, while on, is the account's screen picture.
- The bitrates for each resolution and frame rate.
- The share is published once; a change of resolution or frame rate
  changes the capture, and the others see only the new picture.
- A share asked for while the own backend is down fails at once; it waits
  only while that backend's first connection is under way.
- Whether this machine can share is asked of the engine; a start that
  reaches the adapter on Linux anyway ends with `ShareError::Unavailable`.
- The share's picture has one layer (no simulcast): a second layer is a
  second encode of every frame. Someone on a weak link gets the one
  layer at the bitrate their link takes.
