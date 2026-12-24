# Video in a call: the webcam and the video grid

Date: 2026-12-24
Status: draft. Waiting on the wires, on the emoji branch reaching the top
of the stack.
Wires: to be drawn by the Loaf Design System session from
`design-system-brief-voice-video.md` (shared notes folder); this doc's
"As the wires draw it" is filled in when they are published.
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10505315637
Builds on: [speaking in a call](2026-12-24-voice-audio-design.md) and the
proof of concept `poc/gpui-video` (branch `poc/gpui-video`)

## Why

A call on the desktop app is audio only. This slice lets a person turn
their webcam on, and shows everyone's video in the call's pane. Chris:
"The next agent adds webcam support and shows a video grid."

The rewrite exists in part because the Dart app draws video through a CPU
colour conversion per frame; the proof of concept measured drawing I420
frames on the GPU from GPUI at 3.2 to 4.7 times less CPU. This slice puts
that path into the app.

## Goals

- A person in a call turns their webcam on and off; the others receive it,
  in encrypted calls too.
- The call's pane shows a grid of the people's video.
- The person picks the camera.
- Other people's screen shares are shown.

## Non-goals

- Sharing one's own screen, a window or its audio.
- Background blur or any processing of the picture.
- Settings for resolution, frame rate or codec; choosing which quality of
  someone's video is received.
- Anything the wires don't draw (pinning, full screen, pop-out).
- The iOS app, Windows.

## Anti-goals

- A camera that captures while the app says it is off: the camera's light
  is on only while the camera is on.
- A per-frame copy or conversion that isn't needed (Chris, 2026-12-24:
  "I'm aiming for efficient and fast, not easy."). The ones that stay are
  listed under "Copies per frame".
- `unsafe` in Loaf's workspace crates. The capture code's `unsafe` lives in
  the `Loaf-moe/rust-sdks` fork behind safe methods, as the volume patch
  does. The vendored GPUI crates keep their own lints.
- A timer, retry or queue of ours over one LiveKit or matrix-sdk runs.
- A LiveKit, GPUI or camera-crate type in core's public API.

## Constraints

- `CLAUDE.md`'s design rules, `docs/rust-style.md`, the workspace lints.
- `livekit` 0.15.0 with the fork's `libwebrtc` and `webrtc-sys`, as PR 48
  left them. No new C++.
- `gpui-pre` 0.3.14, gpui-component 0.11.0.
- Camera capture is native per platform, picked by Chris 2026-12-24 (see
  Approaches). Crates are vetted at plan time: `objc2-av-foundation` and
  `objc2-core-video` on macOS, `v4l` on Linux.
- The filter that keeps tokens, TURN credentials and media keys out of the
  log stays as it is.
- Only what the wires show is built.

## What video takes

Read in source 2026-12-24; the inventory in full is
`voice-video-findings.md` in the shared notes folder. One thing was run: the
proof of concept's patch against GPUI 0.3.14 with `git apply --check`.

### What is already there

- `livekit` / `libwebrtc`: a video track fed by frames pushed to it
  (`NativeVideoSource::capture_frame`, `LocalVideoTrack::create_video_track`,
  `publish_track` with `TrackSource::Camera`); simulcast and codec through
  `TrackPublishOptions`; frame encryption with the keys PR 48 sends;
  each remote video as a stream of frames (`NativeVideoStream`, which keeps
  the newest frame and drops older ones); `TrackMuted`, `TrackUnmuted`,
  `TrackPublished`, `TrackUnpublished`; `set_enabled` on a remote
  publication, which stops the backend sending it; safe pixel conversion
  (`libwebrtc::native::yuv_helper`).
- The proof of concept: `VideoStream`, `VideoFrame`, `I420Planes` in
  `gpui-pre`; `surface(frame)` off Apple platforms; the wgpu renderer's
  draw (three plane textures per stream, uploaded once per new frame,
  colour converted in the shader). Its `gpui-pre` half applies to 0.3.14 as
  it is.
- `macos-privacy` 0.1.0 (in the build for the microphone): the camera's
  status, its request and its page in System Settings.
- PR 48: the settings store, the audio panel, Select and Menu, the banner
  slot, `Voices`, the fake media engine.

### What is missing

- **Camera capture and the list of cameras.** No crate in the stack has
  either.
- **Drawing on macOS.** GPUI's Metal renderer draws only NV12 pixel
  buffers; decoded video is I420. The proof of concept covers Linux.
- **The proof of concept on 0.3.14**: its wgpu half (`shaders.wgsl`,
  `wgpu_renderer.rs`) no longer applies and is replayed by hand.
- **`gpui-pre` in the fork.** The emoji branch vendors `gpui-pre-apple`
  and `gpui-pre-wgpu`; the video patch needs `gpui-pre` itself too.
- **Mirroring** the person's own picture.
- **Camera permission**: `NSCameraUsageDescription`, and knowing macOS
  refused.
- **Who sends which picture**, in core, and the camera's state.
- **The grid**: `ui/` draws avatars only.

## Approaches

### Camera capture

1. **Native capture per platform (picked by Chris, 2026-12-24).** macOS:
   AVFoundation through `objc2-av-foundation`; the camera's pixel buffer
   goes to WebRTC and to the screen as it is. Linux: the `v4l` crate; the
   camera's mapped buffer is converted straight into I420. The `unsafe`
   AVFoundation and pixel-buffer calls are in the `Loaf-moe/rust-sdks`
   fork behind safe methods. The most code of ours; no copy that isn't
   needed.
2. **`nokhwa`** (picked first, then dropped the same day): one crate over
   both, used by LiveKit's own example. It copies each frame out of the
   OS's buffer into its own bytes, which are then converted: one copy and
   one pass more per frame than 1.
3. **WebRTC's capturer in C++** through the `webrtc-sys` fork. More C++.

On Linux `v4l` opens `/dev/video*`, which a Flatpak needs device access
for; the camera portal with PipeWire is the sandboxed route and is not in
this slice.

### Drawing on macOS

1. **The proof of concept's primitive in the Metal renderer (picked by
   Chris, 2026-12-24: "This was what we did in the proof of concept to get
   native rendering right?").** A Rust patch to the vendored
   `gpui-pre-apple`: I420 planes as three textures, converted in the
   shader, for frames that arrive in memory. Frames that already are
   pixel buffers (the person's own camera, hardware-decoded video) keep
   GPUI's existing `CVPixelBuffer` path, which draws them without a copy.
   The architecture spec's line on macOS video is updated to say both.
2. **Stock GPUI**: each frame copied into an NV12 pixel buffer on the CPU,
   per person, through `unsafe` CoreVideo calls.

### Where the fork lives

1. **Emoji lands on top of the stack first (Chris, 2026-12-24: "going to
   get the emoji stuff to the top of the stack before you start").** Video
   builds on its `vendor/gpui-pre-apple`, `vendor/gpui-pre-wgpu` and
   `crates/gpui-fork-tests`, and adds `vendor/gpui-pre`. This branch is
   moved onto the emoji branch before any code is written.
2. **Vendored on this branch**, emoji rebasing onto it later.

### Where frames travel

1. **Outside core (this doc's call).** Core says who sends which picture
   and carries the camera's controls; frames go from the desktop's media
   engine straight to the views that draw them. Core keeps no GPUI or
   LiveKit type and never touches a frame.
2. **Through core** as bytes behind a port type: a copy or a trait object
   per frame for nothing core does with them.

## Copies per frame

What each frame goes through, and why what stays, stays:

| Path | Copies and conversions |
|---|---|
| Own camera to the encoder, macOS | none of ours. A hardware encoder reads the pixel buffer; a software encoder (VP8) converts it to I420 once, inside WebRTC |
| Own camera to the screen, macOS | none: the same pixel buffer is drawn |
| Own camera, Linux | one conversion from the camera's format (YUYV, or MJPEG decoded) into I420, which the encoder needs; that I420 buffer is the one sent and the one drawn |
| Received video decoded in software (VP8), both platforms | one upload of the planes to the GPU per new frame. No conversion: the shader does it |
| Received video decoded in hardware, macOS | none: the pixel buffer is drawn |
| A window repainting faster than the video | nothing: a frame is uploaded once, by its generation |

The upload of software-decoded frames goes away only with hardware decode
and buffer import, which is its own card:
https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10636754152

Which codec is sent and received decides more CPU than any copy here: VP8
is software both ways. Which codecs Element Call takes and sends is read
in the real call before a codec other than the SDK's default is proposed
to Chris.

## What the user sees

Decided by Chris 2026-12-24. Where each control sits, the grid's layout
and sizing, and how everything looks are the Loaf Design System session's.

- **The webcam** is turned on and off by the person, in a call.
- **Which camera**: the most recently used one, or the system's default;
  chosen in the panel the call section's settings control opens.
- **You see yourself**, mirrored. The others receive the picture as the
  camera took it (this doc's reading of "most apps mirror you").
- **A person without video shows as their avatar**, and people without
  video are moved to the side.
- **Speaking and muted marks** show on video tiles.
- **macOS refused the camera, and no camera**: the microphone's banner
  pattern.
- **Other people's screen shares are shown.**
- **A call is always joined with the camera off** (Chris, 2026-12-24:
  "Always off").
- **A connection that drops and comes back keeps the camera as it was**
  (Chris, 2026-12-24: "if we have a blip and disconnect and we're
  reconnecting, we can reconnect with it on"). Off on joining is about a
  new join, not about the same call reconnecting.
- **Remembered between runs**: the chosen camera.

### As the wires draw it

To come.

## The GPUI fork

The emoji branch's fork (`vendor/gpui-pre-apple`, `vendor/gpui-pre-wgpu`,
crates.io's 0.3.14 with its patch, wired by `[patch.crates-io]`) gains
`vendor/gpui-pre` 0.3.14. One commit holds `gpui-pre` unmodified, so the
video patch is a diff from it.

- `gpui-pre`: the proof of concept's `elements/video_frame.rs`, and
  `surface(frame)`, `Window::paint_video_frame` and `PaintSurface` carrying
  a frame, on every platform. New: a surface can be mirrored left to
  right, pixel-buffer surfaces included, and fills its bounds cropped or
  fits whole (`ObjectFit`, which `Surface` already takes).
- `gpui-pre-wgpu`: the proof of concept's `wgpu_video.rs` and its hunks in
  `shaders.wgsl` and `wgpu_renderer.rs`, replayed on 0.3.14.
- `gpui-pre-apple`: the same primitive in `metal_renderer.rs` and its
  shader: three `R8Unorm` textures per stream, uploaded only on a new frame
  generation, BT.601 or BT.709, limited or full range, streams not painted
  in a frame evicted. Its `CVPixelBuffer` path stays.
- `crates/gpui-fork-tests` (the emoji branch's) gains frame validation and
  naga validation of the wgpu shaders, ported from the proof of concept's
  `tests/patch.rs`.
- Corner radii on a surface are not added unless the wires need them.

## The capture code in the rust-sdks fork

On the fork's branch, beside the volume patch, Rust only:

- macOS camera capture over `objc2-av-foundation`: the list of cameras
  (name, the system default), and a capture session asked for NV12 full
  range, the one pixel format GPUI's Metal renderer draws. Each frame is
  handed out once as a `libwebrtc` native buffer wrapping the pixel buffer
  (for `NativeVideoSource::capture_frame`) and as a retained
  `CVPixelBuffer` (for GPUI), through safe methods.
- A safe method that gives a received frame's pixel buffer retained, when
  the frame has one (today `get_cv_pixel_buffer` returns a raw pointer).
- Where this lives in the fork (a module of `libwebrtc` or a crate beside
  it) is settled at plan time. The pinned commit in `Cargo.toml` moves;
  pushing the fork's branch is asked of Chris.

## Core

### The API

```rust
impl Calls {
    /// Turns this device's camera on in the account's call.
    pub fn turn_camera_on(&self);
    /// Turns it off.
    pub fn turn_camera_off(&self);
    /// Uses `choice` as the camera, now and in later calls.
    pub fn choose_camera(&self, choice: CameraChoice);
    /// The machine's cameras as they are now.
    pub fn cameras(&self) -> Result<Cameras, CallError>;
    /// Who in the account's call sends which picture, this device's
    /// included, now and as it changes.
    pub fn pictures(&self) -> Pictures;
}

pub enum CameraChoice { SystemDefault, Camera(CameraId) }
pub struct Cameras { pub cameras: Vec<Camera>, pub default: Option<String> }
pub struct Camera { pub id: CameraId, pub name: String }

/// This device's camera in the call.
pub enum CameraState {
    Off,
    /// Turned on; not sent yet.
    Starting,
    On,
    /// Turned on and not sent, for the reason held.
    NotSeen(NotSeen),
}

pub struct Picture {
    pub user: UserId,
    pub kind: PictureKind,
    /// Names the picture to whatever draws it.
    pub id: PictureId,
    /// Whether it is this device's own.
    pub own: bool,
}
pub enum PictureKind { Camera, Screen }
```

- `Call` gains `camera: CameraState`. `AudioSettings` gains the chosen
  camera, kept in the same stored value (the settings type's name is the
  builder's to revisit).
- A camera is known by its name, as an audio device is.
- `pictures` is empty outside a call. A person on two devices with two
  cameras has two pictures.
- `PictureId` is opaque to core's callers: the desktop's media engine made
  it and hands out the frames it names.
- Turning the camera on with no call does nothing: the control exists in a
  call only.

### Errors

Why this device isn't seen is its own type, `NotSeen`. None ends the call:

| Variant | When |
|---|---|
| `CameraRefused` | the OS refused camera access |
| `NoCamera { text }` | the machine has no camera, or the chosen one can't be opened or stopped giving frames |
| `CameraNotSent { host, text }` | the backend refused the published track, whole |

A camera whose own backend is down is `Starting` until that backend is
back; the audio slice's "you can't be heard" already says why.

### In a call

- The camera is published on the homeserver's own backend, where the
  microphone is. In an encrypted call it is published only after the first
  key was sent, as the microphone is.
- Turning it on: macOS is asked for access first when it hasn't been; then
  capture starts, the track is published the first time and unmuted after.
  Turning it off mutes the track and stops capture, so the camera's light
  goes out.
- Choosing another camera while on switches capture; the track stays.
- A camera that stops giving frames (unplugged) is `NotSeen(NoCamera)`;
  nothing falls back to another camera. Turning it on again uses the
  choice, or the default when the chosen one is absent.
- Leaving the call turns the camera off.
- While a connection reconnects, the camera's state is kept and capture
  goes on. LiveKit's own reconnect brings the published tracks back
  (read in the real call, not yet in source). When core connects to the
  own backend anew within the same call, a camera that was on is started
  on the new connection.
- Published with the SDK's defaults: VP8, simulcast on, the layers it
  computes (this doc's call: VP8 is what Element Call sends; checked in the
  real call).
- Others' camera and screen share tracks are subscribed as they are today
  (the SDK subscribes to everything). While nothing draws a picture its
  track is switched off with `set_enabled(false)`, so the backend stops
  sending it, and on again when it is drawn (this doc's call: nine people's
  video isn't decoded while a text channel is open).

### The port

```rust
pub trait MediaEngine {
    // as today, and:
    /// The machine's cameras as they are now.
    fn cameras(&self) -> Result<Cameras, MediaError>;
    /// Captures from `choice` from here on, in a call under way too.
    fn choose_camera(&self, choice: &CameraChoice);
}

pub trait MediaConnection {
    // as today, and:
    /// Starts capturing and sending this device's camera; how it went
    /// comes as `CameraSent` or `CameraNotSent`.
    fn start_camera(&mut self);
    /// Stops capturing and sending it.
    fn stop_camera(&mut self);
}

pub enum MediaEvent {
    // as today, and:
    CameraSent,
    CameraNotSent(MediaError),
    /// The pictures the connection carries, whole, each time one changes.
    Pictures(Vec<MediaPicture>),
}
pub struct MediaPicture { pub identity: String, pub kind: PictureKind, pub id: PictureId }
```

`MediaError` gains `CameraRefused` and `NoCamera { message }`. The fake
engine gains scripted cameras, refusals and pictures, and a record of the
camera being started, stopped and chosen.

## Desktop

- `platform/camera.rs`: one type over the platform's capture: the list of
  cameras, and a capture that hands each frame on. macOS: the fork's
  AVFoundation capture. Linux: `v4l`, each mapped buffer converted to I420
  with `yuv_helper`. Asked for 1280 by 720 at 30 frames a second, or the
  nearest the camera offers (this doc's call).
- `platform/media_engine.rs`: the camera's frames go to the track's
  `NativeVideoSource` and to the person's own picture; each remote video
  track gets a `NativeVideoStream`; `Pictures` from the track events;
  `set_enabled` as pictures are drawn or not. A picture's newest frame is
  held where its view reads it: a pixel buffer when the frame has one in
  the format GPUI draws, otherwise a GPUI `VideoFrame` wrapping libwebrtc's
  I420 buffer without a copy. A frame arriving wakes the views that draw
  it.
- macOS: `Info.plist` gains `NSCameraUsageDescription` (the design
  system's sentence). Access goes through `macos-privacy`, as the
  microphone's does.
- Linux: V4L2 through `v4l`; nothing asks for permission.
- `ui/`: the components the wires name, the video tile among them, drawn
  with `surface(frame)`.
- `features/shell/`: the camera control, the camera picker in the panel,
  the grid in the voice pane, the banners; drawn from `pictures()`,
  `voices()`, the call's `camera` and `cameras()`.
- `messages.rs`: every new word, and one sentence per new error.

## Tests

- **Fork:** frame validation; naga validation of the wgpu shaders.
- **Core, on `MatrixMockServer` with `FakeMediaEngine`:** turning the
  camera on starts it on the own backend, and in an encrypted call only
  after the key went out; off stops it; a refused camera, no camera and a
  refused track each leave the call connected with the reason in `camera`;
  leaving stops the camera; `pictures` names each person's camera and
  screen share from the connections' identities, the own one marked; the
  chosen camera reaches the engine and survives a restart of the session.
- **Desktop, adapter:** the conversions between LiveKit's and the port's
  types, and on Linux from a camera frame's format to I420.
- **Desktop, `TestAppContext`, fake engine:** whatever the wires show.
- **By running the app:** a real call with a second client: Chris's camera
  is seen by the other side; the other side's video shows in the grid;
  off and on; switching cameras; an encrypted room; a screen share from
  the other side. Screenshots of each wire state. Which room and when is
  Chris's call. Linux drawing and capture are Chris's to check: this
  session has a Mac only.

## Order of the work

One plan. First the fork: vendor, replay the patch, add the Metal
primitive, and show synthetic frames in a throwaway window on macOS. Then
a throwaway capture through AVFoundation drawn in that window and pushed
to a video source, which settles that the camera gives NV12 full range,
that the pixel buffer reaches WebRTC and the screen uncopied, and what a
hardware-decoded frame's format is. If any fails, the work goes back to
Chris with what was found. Then core against the fake engine, the adapter, and a real
call with video before the grid is drawn. The components and the grid come
last, from the published wires.

## Left to the builder

- Module layout and private names.
- How a frame's arrival wakes the views.
- How the fake engine is scripted.

## Calls made while writing this

Marked so Chris can overrule them:

- Frames never pass through core.
- The others receive the picture unmirrored.
- The camera is captured only while on, and leaving a call turns it off.
- A camera that goes away mid-call is an error, with no fallback.
- VP8 with simulcast, the SDK's defaults.
- Pictures nobody draws are switched off at the backend.
- The camera is asked for 1280 by 720 at 30 frames a second.
- A person's two devices show as two pictures.
