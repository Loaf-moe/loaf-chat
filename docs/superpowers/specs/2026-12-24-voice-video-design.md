# Video in a call: the webcam and the video grid

Date: 2026-12-24
Status: approved by Chris 2026-12-24
Plan: [voice video](../plans/2026-12-24-voice-video.md)
Stacked on: `claude/one-person-rooms` (PR 50), which is on the emoji
branch (PR 49) and PR 48
Wires: the "Voice channels" page of the Loaf Chat wires canvas
(https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf), version
1798171181-3213, boards approved by Chris 2026-12-24: VideoStarting,
VideoOnlyYou, VideoEveryone, VideoSome, VideoWaiting, VideoShare,
VideoTileMenu, VideoShareMenu, VideoPanel, VideoPicker,
VideoPanelNoCamera, VideoBlocked, VideoNoCamera, VideoNotStarted, and the
camera control and camera group on CallJoining, CallJoined, CallEncrypted,
CallReconnecting, CallText and the eleven Audio boards, each light and
dark
Component specs: VideoGrid and Segmented (new), CallSection ("The
camera"), Popover ("Call settings panel", "A video tile's popover") and
PeopleGrid (changed) in the Loaf design system
(https://claude.ai/artifact/VLqWvdRRxLSKTmU7Gy7Bkx), version
1798171132-b6bb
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
- Other people's screen shares are shown, and a share's sound has its own
  level.
- A picture can be shown cropped to fill its tile or whole.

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
  `objc2-core-video` on macOS; on Linux `ashpd` for the camera portal
  and `kodecs-pipewire` for PipeWire.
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

The Linux camera moved from `v4l` to the camera portal and PipeWire on
2027-01-01, so that it works inside the Flatpak with no device access:
`2027-01-01-camera-portal-design.md`.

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
| Own camera to the encoder, macOS | none: VideoToolbox reads the pixel buffer. See `2026-12-27-hardware-video-codecs-design.md`, "Copies per frame", for every path since `loaf-codecs` |
| Own camera to the screen, macOS | none: the same pixel buffer is drawn |
| Own camera, Linux | one copy of the camera's NV12 into a packed picture, or one conversion from YUY2 into NV12, which the encoders take; that NV12 picture is the one encoded and the one drawn, with one upload of its planes to the GPU per frame drawn |
| Received video decoded in software, both platforms | one upload of the planes to the GPU per new frame. No conversion: the shader does it |
| Received video decoded in hardware, macOS | none: the pixel buffer is drawn, turned in the shader when the sender marked a rotation |
| A window repainting faster than the video | nothing: a frame is uploaded once, by its generation |

The upload of software-decoded frames goes away only with hardware decode
and buffer import, which is its own card:
https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10636754152

Which codec is sent and received decides more CPU than any copy here.
The camera is sent as H.264 from a hardware encoder, and every codec is
decoded in hardware where the machine can:
`2026-12-27-hardware-video-codecs-design.md`.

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

Chris's picks on the boards, as the design system session reported them.
The component specs are the standard for every value.

- **Camera control**: second in the call section, between mute and
  settings. Off: ghost, Lucide `video-off`, "turn camera on". On: Lucide
  `video` with the neutral active fill held, "turn camera off". Starting:
  Lucide `video`, disabled.
- **Call settings**: the settings control is now "call settings". Its
  panel gains a third group, "camera": a Select and no slider. With no
  camera the Select is disabled and reads "No camera". "A change is
  applied at once and kept between runs."
- **The video grid** takes the People grid's place in the pane "once
  anyone sends a camera or a screen share". Tiles are 16:9, "all one
  size, `space-2` apart, centred in the pane across and down. The grid
  uses the number of columns that makes the tiles biggest while every
  tile fits in the pane; a last line that is not full is centred."
  Worked out again "when someone joins, leaves, turns video on or off, or
  the pane resizes". In the order people joined.
- **People without video** "move to a column at the right, 88px wide and
  `space-4` from the tiles, centred down", each a 52px Avatar with the
  name under it and the Avatar's speaking and muted marks. The column
  scrolls.
- **A screen share** "takes the whole tile area as one tile on
  `forest-900`, shown whole", its pill reading Lucide `monitor` and
  "Juno's screen". Everyone moves to the column, the sharer first: people
  on video as an 88px tile, the others as avatars. With two shares the
  newest takes the stage.
- **A tile**: `radius-lg` corners with "the picture clipped to them"
  (`radius-md` on the 88px tiles); the name in a pill bottom left; a 12px
  `mic-off` before the name when muted; the speaking ring and halo around
  the tile; before the first frame the person's 52px Avatar at 60% on
  `surface-sunken`; the person's own tile "mirrored on their own screen
  only". Not pressable.
- **Fill or fit**: "A camera starts as fill, a screen share as fit."
  "The choice holds for that picture until the call ends."
- **A tile's popover**, on right-click, at the pointer, 240px: another
  person's camera has their volume and a Segmented "fill / fit"; a screen
  share has "a Slider for the share's own sound (0 to 200%, notch at
  100%), then the Segmented"; the person's own camera has the Segmented
  only. "The share's sound is its own level, apart from the volume of the
  person sharing."
- **When the camera can't start** "the control goes back to off and stays
  enabled", with a Banner in the slot above the card:
  - Warning, "camera blocked" / "macOS denied loaf access to the camera."
    with "open settings" (System Settings, Privacy, Camera); it stays
    "until the camera starts or the call ends". On Linux the line is "The
    desktop portal denied loaf access to the camera.", with no action.
  - Warning, 5 seconds, "no camera" / "This Mac has no camera."
  - Danger, 5 seconds, "camera didn't start" / the one sentence naming
    what failed ("FaceTime HD Camera is in use by another app.",
    "FaceTime HD Camera was disconnected.", "FaceTime HD Camera isn't
    connected.", "FaceTime HD Camera failed: <text> (AVFoundation error
    <code>).", "The call server refused the camera track.").
- `NSCameraUsageDescription`: "loaf uses the camera so the people in your
  call can see you."
- A right-click on a person in the column who sends no picture opens
  their volume at the pointer, as a tile's popover opens (Chris's call:
  the wires draw popovers for tiles only). The account's own entry opens
  nothing. It closes when the last picture ends and the people grid has
  the pane again.
- Not drawn, so not built: any left-click action on a tile, pinning, full
  screen, a second stage for a second share, sharing one's own screen.

### As the shell builds it

- On Linux "This Mac has no camera." reads "This computer has no camera.",
  as the microphone's sentence does. Linux has no settings page for the
  camera, so "camera blocked" can't occur there.
- A person who joined from two devices shows once, as the People grid
  says: their picture is the camera of the first of their devices that
  sends one. For the account's own person, this device's camera is the
  picture whenever it is on, so the person always sees the camera that is
  capturing, mirrored; a camera or share from their other device shows as
  anyone else's does.
- Turning the camera on while the homeserver's own call backend is down
  (its connection failed) fails at once: the control goes back to off
  and "camera didn't start" shows with that backend's sentence, each
  time it is pressed. Turned on while that backend is still being
  connected to for the first time, the camera waits as `Starting`; if
  the connection then fails, the camera is off with the same banner.
- A share's sound level is kept until the call ends, as its fill or fit
  is. It starts at 100%.
- The call settings panel lists the cameras when it opens, as it does the
  audio devices. A chosen camera the machine doesn't have now is what the
  Select reads, with no row ticked.
- A camera that stops giving frames while on (unplugged) turns the
  control off and shows "camera didn't start" with its sentence.
- "camera blocked" shows for as long as the call's camera is refused. It
  goes when the camera is turned on again and comes back if macOS still
  refuses. Every other failure shows for 5 seconds each time it happens,
  the same failure twice included: each is an event from
  `Calls::camera_failures()`, so none is lost between two reads of the
  call's status.
- The sentence under "camera didn't start" is one per `CameraError`,
  written in `messages.rs`, naming the camera and the cause: "<camera>
  is in use by another app.", "<camera> was disconnected.", "<camera>
  couldn't be opened: <text> (<code>).", "<camera> couldn't be set up:
  <text> (<code>).", "<camera> stopped: <text> (<code>).", "<camera>
  gives <format> pictures, which loaf doesn't capture.", "<camera>
  couldn't be opened: <PipeWire's text>." and "<camera> stopped:
  <PipeWire's text>." ("The camera" when PipeWire failed before it
  listed the cameras), "This desktop has no camera portal
  (org.freedesktop.portal.Camera), and PipeWire didn't connect: <text>.",
  "macOS couldn't be asked for the camera: <text>." (on Linux "The
  desktop's portal couldn't be asked for the camera: <text>."), "macOS
  asked for the camera and got no answer.", "<camera> couldn't be set up: the capture session refused
  its input." (or "its output."), "<camera> stopped: the system gave no
  error.", "<camera> couldn't be opened: the thread that reads it didn't
  start (<text>).", "The camera's capture ended without reporting an
  error."; and for the
  backend, "<host> didn't take the camera: <text>.", "<host> has no
  camera from this device after reconnecting.", "Can't reach <host>.".
  The wires' "The call server refused the camera track." is not used:
  it names no server.
- While the camera starts, its disabled control is labelled "turn camera
  off": the wires give its icon and no label.
- A picture's fill or fit is kept by picture: a camera turned off and on
  again is a new picture and starts as fill.
- With two shares the older one isn't drawn anywhere; its sharer is in the
  column like anyone else.
- A tile's popover closes when its picture ends, when another popover
  opens, and when the pane shows another room. One popover is open at a
  time: the call settings panel, someone's volume, or a tile's popover.
  The shell holds each as the branch below does (`CallSettingsShown`,
  `VolumeShown`, and `tile_menu`), so the panel and a volume fade out
  where they were; the click that opens one lands outside the one that
  is open and closes it, and a volume and a tile's popover, which float
  in the same pane, replace each other in the shell.
- The call settings panel's popover is named "call settings" and its
  module `call_settings_panel.rs`; the audio panel's name is gone.

## The GPUI fork

The emoji branch's fork (`vendor/gpui-pre-apple`, `vendor/gpui-pre-wgpu`,
crates.io's 0.3.14 with its patch, wired by `[patch.crates-io]`) gains
`vendor/gpui-pre` 0.3.14. One commit holds `gpui-pre` unmodified, so the
video patch is a diff from it.

- `gpui-pre`: the proof of concept's `elements/video_frame.rs`, and
  `surface(frame)`, `Window::paint_surface_source` and `PaintSurface`
  carrying a pixel buffer or a frame (`SurfaceSource`), on every platform.
  New: a surface can be mirrored left to right (`Surface::mirrored`),
  pixel-buffer surfaces included, and fills its bounds cropped or fits
  whole (`ObjectFit`, which `Surface` already takes). `PaintSurface` holds
  the part of the picture that shows (`bounds`), where the whole picture
  lies (`picture_bounds`), the corner radii and the flip.
- A frame carries the rotation its sender marked it with (phones send
  one) as a `VideoRotation`, the fourth argument of `VideoStream::frame`.
  `VideoFrame::display_size` is the upright size layout fits, and
  `VideoRotation::texture_rows` gives both shaders the rows that turn and
  flip the texture coordinates, so no frame is rotated on the CPU. A
  pixel buffer carries its rotation too (`SurfaceSource::Surface(buffer,
  rotation)`, made by `SurfaceSource::drawable(buffer, rotation)`), and
  `VideoRotation::upright(size)` is the upright size of either.
  A frame may be of any size but zero: a simulcast layer can be odd, and
  its chroma planes are then half its size rounded up.
- `gpui-pre-wgpu`: the proof of concept's `wgpu_video.rs` and its hunks in
  `shaders.wgsl` and `wgpu_renderer.rs`, replayed on 0.3.14.
- `gpui-pre-apple`: the same primitive in `metal_renderer.rs` and its
  shader: three `R8Unorm` textures per stream, uploaded only on a new frame
  generation, BT.601 or BT.709, limited or full range, streams not painted
  in a frame evicted (`metal_video.rs`). A stream holds two sets of
  textures and a newer frame goes into the set the frame before it wasn't
  drawn from, so the CPU never writes the textures the newest command
  buffer reads. A renderer keeps one frame's textures per stream, so a
  scene draws one frame of a stream. Its
  `CVPixelBuffer` path stays and shares the vertex shader, the corners
  and the flip.
- `crates/gpui-fork-tests` (the emoji branch's) gains frame validation and
  naga validation of the wgpu shaders, ported from the proof of concept's
  `tests/patch.rs`, and render tests: each renderer draws frames of four
  colour bars to an image and the test reads pixels back (colours, flip,
  each turn, rounded corners, a picture larger than its bounds, a newer
  frame, two streams). The render tests run on macOS only, where the wgpu
  renderer draws on Metal (its instance now asks for the Metal backend
  too); CI's runners have no GPU.
- Rounded corners: a surface takes corner radii, as GPUI's images do,
  clamped to half its visible bounds as theirs are.
  `PaintSurface` carries them and the two surface shaders call the
  `quad_sdf` the image shaders already use, on the tile's visible bounds
  (a filled picture is larger than its tile). About 40 lines in files the
  patch already changes; no cost per frame worth naming. Built in this
  slice: the wires draw rounded and Chris approved this doc without
  deferring it.

## The capture code in the rust-sdks fork

On the fork's branch, beside the volume patch, Rust only:

- macOS camera capture over `objc2-av-foundation`: the list of cameras
  (name, the system default), and a capture session asked for NV12 full
  range, the one pixel format GPUI's Metal renderer draws. Each frame is
  handed out once as a `libwebrtc` native buffer wrapping the pixel buffer
  (for `NativeVideoSource::capture_frame`) and as a retained
  `CVPixelBuffer` (for GPUI), through safe methods.
- A safe method that gives a received frame's pixel buffer retained, when
  the frame has one: `NativeBuffer::retained_pixel_buffer` (today
  `get_cv_pixel_buffer` returns a raw pointer).
- It is the module `libwebrtc::camera_capture` (macOS only), reached as
  `livekit::webrtc::camera_capture`: `cameras()`, `default_camera()` (the
  system's preferred camera), and `CameraCapture::start(unique_id,
  on_event)`, stopped when dropped. It captures at 1280 by 720 where the
  camera has that size, at the camera's own frame rate, and AVFoundation
  drops a frame that arrives while the one before is still being handled.
  `on_event` gets `CaptureEvent::Frame(CapturedFrame)` for each frame and
  `CaptureEvent::Stopped(CaptureError)` once, when the camera is
  disconnected or its session fails. `CaptureError` is `NotFound`,
  `Refused`, `InUse`, `Disconnected` (each only for an error of
  AVFoundation's own domain), `InputRefused`, `OutputRefused`,
  `StoppedWithoutError`, or `Other` with the error's domain, code and
  text. The app reads a refused input or output as `SessionRefused` with
  the part, a stop with no error as `StoppedWithoutError`, and `Other`
  as `Failed` with "<domain> error <code>". Every event, a stop
  included, is reported on the capture's own queue.
- Camera access is asked by the app before a capture starts: with access
  not yet asked, a capture starts and no frame arrives.
- The bindings it adds to the build: `objc2-core-media` (new to the lock
  file) beside the `objc2` crates already there.
- The pinned commit in `Cargo.toml` moves; pushing the fork's branch is
  asked of Chris.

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
    pub fn cameras(&self) -> Cameras;
    /// Each time the camera couldn't be started or stopped being sent,
    /// with the reason, as it happens.
    pub fn camera_failures(&self) -> Result<CameraFailures, Ended>;
    /// Who in the account's call sends which picture, this device's
    /// included, now and as it changes.
    pub fn pictures(&self) -> Result<Pictures, Ended>;
    /// How loud `person`'s screen share is heard, until the call ends.
    pub fn set_share_volume_of(&self, person: &UserId, volume: PersonVolume);
}

/// `From<Option<CameraId>>`: none is the system's default.
pub enum CameraChoice { SystemDefault, Camera(CameraId) }
pub enum Cameras {
    Listed { cameras: Vec<Camera>, default: Option<CameraId> },
    Unlisted, // the machine has a camera the system doesn't list yet (Linux, before the portal lets the app in)
}
pub struct Camera { pub id: CameraId, pub name: String }

/// This device's camera in the call.
pub enum CameraState {
    /// `unseen`: why it last couldn't be started or stopped being sent
    /// in this call.
    Off { unseen: Option<NotSeen> },
    /// Turned on; not sent yet.
    Starting,
    On,
}

pub struct Picture {
    pub user: UserId,
    pub kind: PictureKind,
    /// Names the picture to whatever draws it.
    pub id: PictureId,
    /// Which device sends it.
    pub sender: PictureSender,
}
pub enum PictureKind { Camera, Screen }
pub enum PictureSender { ThisDevice, AnotherDevice }
```

- `camera_failures()` and `pictures()` are `Err(Ended)` once the session
  has ended, as the handles of the branches below are; `Calls::settings()`
  (`CallSettingsChanges`) is too. The desktop's `Bridge::observe_call`
  passes that on with `?`, and shows nothing of its own for it.
- `Call` gains `camera: CameraState`. `CameraState::Off` holds
  `unseen`, why the camera last failed to start or stopped in this call:
  a reason exists only while the camera is off, and turning the camera
  on or off by hand leaves none. A failed start leaves the camera `Off`,
  as the wires say. Each failure is also sent on `camera_failures()`
  (`Reports<NotSeen>`, the broadcast the device fallbacks use), which is
  what the apps show: the status is a `watch` and drops states that are
  replaced before they are read.
- `Call` gains `share_volumes` and `share_volume_of(person)`, how loud
  each share is heard where that was set in this call, for the slider
  that sets it to read back. People's volumes and their shares' volumes
  are both a `PersonVolumes`.
- `Cameras::new`, `Camera::new` build the list; listing the cameras
  can't fail (a platform that can't read its cameras lists none, and the
  start says why).
- `Cameras::chosen(choice)` is the camera a choice is captured from: the
  chosen one when the machine has it, else the system's default;
  `Cameras::chosen_index(choice)` is where it is in the list, which the
  platforms' captures index their own list of devices by.
  `CallSettings` gains the chosen camera, kept in the same stored value
  (the settings type's name is the builder's to revisit).
- A screen share's sound is played at playback volume times the share's
  own level. A person's volume no longer applies to their share's sound.
- Whether a picture is shown filled or fitted is the app's state, not
  core's.
- A camera is known by its name, as an audio device is.
- `pictures` is empty outside a call. A person has at most one camera
  picture and one screen picture: those of the first of their devices
  that sends each, except that this device's own camera, when on, is the
  account's camera picture.
- `PictureId` is opaque to core's callers: the desktop's media engine made
  it and hands out the frames it names.
- Turning the camera on with no call does nothing: the control exists in a
  call only.

### Errors

Why this device isn't seen is its own type, `NotSeen`. None ends the call:

| Variant | When |
|---|---|
| `Camera(CameraError)` | the camera isn't captured, for the reason held |
| `BackendUnreachable { host }` | the backend gave no answer when it was sent the camera |
| `CameraNotSent { host, text }` | the backend refused the published track, whole |
| `CameraNotSentAgain { host }` | after a reconnect the backend no longer has the camera |
| `Backend(CallError)` | the own backend isn't connected, for the reason held |

`CameraError` says why a camera isn't captured; each is an outcome the
apps word differently, and what has no variant arrives whole:

| Variant | When |
|---|---|
| `AccessRefused` | the OS, or on Linux the desktop's camera portal, refused this app the camera |
| `AccessUnanswered` | the OS asked the person and got no answer |
| `AccessNotAsked { text }` | the OS couldn't be asked (no usage description), or the camera portal failed otherwise than by a refusal, with its text |
| `NoCamera` | the machine has no camera |
| `NoPortalNorPipeWire { text }` | the desktop has no camera portal and its PipeWire didn't connect, with PipeWire's text (Linux) |
| `PipeWire { camera, step, text }` | PipeWire failed it at `PipeWireStep::{Connect, Capture}`, with PipeWire's text; `camera` is `None` when it failed before it listed the cameras (Linux) |
| `InUse { camera }` | another app holds it |
| `Disconnected { camera }` | unplugged, or gone since it was listed |
| `WrongFormat { camera, format }` | it gives no format that is captured; `format` is the format's four-character code |
| `SessionRefused { camera, part }` | the system's capture session refused its `SessionPart::{Input, Output}` (macOS) |
| `Failed { camera, step, code, text }` | the system failed it at `CameraStep::{Open, Configure, Capture}`, with the system's code and text |
| `StoppedWithoutError { camera }` | the system stopped capturing it and gave no error (macOS) |
| `CaptureLost` | the code that captures it ended without reporting why: a start that panicked or was cancelled (logged), or a capture whose reports ended |

The adapter holds the camera of a connection as one value,
`Camera::{Off, Starting { starting, wanted }, On(capture)}`. `wanted` is
shared with the start and is the only place that says whether a
starting camera is still on: a start whose camera was turned off runs
to its end, so a track it publishes is kept, and what it captured is
dropped; turned on again before then, the same start is wanted again.
A start ends as `CameraStart::{Started, TurnedOff}`. The published
track is kept beside the camera and isn't sent while the camera is off.
A start made while one is yet to be answered gets that one's answer.

`Starting` covers macOS's prompt, the camera opening and the track being
published. It also covers a camera turned on while the own backend is
being connected to for the first time, or before an encrypted call's
first key is sent: the camera starts once that is done, and is `Off`
with `NotSeen::Backend` if that connection fails.

### In a call

- The camera is published on the homeserver's own backend, where the
  microphone is. In an encrypted call it is published only after the first
  key was sent, as the microphone is.
- Turning it on: macOS is asked for access first when it hasn't been; then
  capture starts, the track is published the first time and unmuted after.
  Turning it off mutes the track and stops capture, so the camera's light
  goes out.
- Choosing another camera while on switches capture; the track stays.
- A camera that stops giving frames (unplugged) is
  `NotSeen::Camera(CameraError::Disconnected)`, or the `Failed` of the
  `Capture` step; nothing falls back to another camera. Turning it on again uses the
  choice, or the default when the chosen one is absent.
- Leaving the call turns the camera off, and so does the call ending by
  itself. An answer to a start that comes after the camera was turned off
  is dropped.
- Turning the camera on or off and a share's level reach the call the
  account is in or is joining, and no other: each call starts with the
  camera off and every share as sent.
- While a connection reconnects, the camera's state is kept and capture
  goes on. LiveKit's own reconnect brings the published tracks back: a
  resumed connection keeps them, and after a full reconnect `livekit`
  0.15.0 publishes every local track again itself (`handle_restarted` in
  `room/mod.rs`) and reports each with `RoomEvent::LocalTrackRepublished`,
  whose publication has a new id. A track it fails to publish again is
  only logged, so when the room is connected again the adapter reads
  whether the camera's track is still published and reports
  `CameraNotSent(CameraUnsent::NotSentAgain)` if it is not.
- Published as H.264 that Loaf's own encoder produces, one layer, no
  simulcast: `2026-12-27-hardware-video-codecs-design.md`. (This doc first
  said VP8 with simulcast, the SDK's defaults; Chris, 2026-12-26: "I want
  the camera on H.264 on macos.")
- Others' camera and screen share tracks are subscribed as they are today
  (the SDK subscribes to everything). While nothing draws a picture its
  track is switched off with `set_enabled(false)`, so the backend stops
  sending it, and on again when it is drawn (this doc's call: nine people's
  video isn't decoded while a text channel is open). The shell tells the
  engine which pictures are drawn when the call changes and when another
  room is opened, never while drawing a frame. Drawn are the cameras
  and the newest share; an older share isn't received.
- This device's camera is a new picture each time it is turned on: turning
  it off ends its picture and clears its last frame.
- A camera turned off while it is still opening is closed as soon as it
  has opened, before any frame is sent.

### The port

```rust
pub trait MediaEngine {
    // as today, and:
    /// The machine's cameras as they are now.
    fn cameras(&self) -> Cameras;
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
    /// Plays `identity`'s screen share sound at `volume` from here on.
    fn set_share_volume(&self, identity: &str, volume: PlayedVolume);
}

pub enum MediaEvent {
    // as today, and:
    CameraSent,
    CameraNotSent(CameraUnsent),
    /// The pictures the connection carries, whole, each time one changes.
    Pictures(Vec<MediaPicture>),
}
pub struct MediaPicture { pub identity: String, pub kind: PictureKind, pub id: PictureId }
```

`CameraUnsent` is why the camera isn't sent, apart from the audio's
`MediaError`: `Camera(CameraError)`, `Unreachable`, `NotTaken { message }`
(the backend's refusal, whole) and `NotSentAgain`. The fake engine gains
scripted cameras, refusals and pictures, and a record of the camera being
started, stopped and chosen.

## Desktop

- `platform/camera.rs`: one type over the platform's capture: the list of
  cameras, and a capture that hands each frame on. macOS: the fork's
  AVFoundation capture. Linux: `PipeWire`, on the connection the
  desktop's camera portal opens, or on the session's own `PipeWire` on a
  desktop with no camera portal (`2027-01-01-camera-portal-design.md`). The
  cameras are the `PipeWire` nodes whose role is a camera's, each known
  by its node's name and shown by its description, the first the default. A camera is asked for NV12, or
  YUY2 when it has none, at 1280 by 720 and 30 frames a second and gives
  the nearest it has; `platform/pipewire_video.rs`, which the screen
  share reads too, hands each buffer over on the stream's thread. NV12
  is copied once into a packed NV12 picture; YUY2 is converted once into
  one with libyuv's `YUY2ToNV12`, which the fork binds. That picture is
  both encoded and drawn. Behind a portal that hasn't let the app in,
  the list is `Cameras::Unlisted` when the portal says the machine has
  a camera, and a start is `AccessRefused`. A node that goes away is
  `Disconnected`; `PipeWire`'s own failures are `PipeWire` with the step
  and its text, and `NoPortalNorPipeWire` on a desktop with no camera
  portal whose `PipeWire` didn't connect. A frame shorter than its
  picture is skipped. Not run on a real camera: it was compiled, linted
  and its conversion, node list and errors tested on Linux, with no
  camera to open.
- `platform/device_access.rs`: `GuardedDevice::{Microphone, Camera}`
  asks macOS for either and gives `Access::{Allowed, Refused, Unanswered,
  NotAsked { text }}`; Linux asks the desktop's camera portal for the
  camera, a desktop with none being `Allowed`, and always allows the
  microphone. It takes the place of the
  branch below's `microphone_access.rs`: the microphone is published
  through it, a refusal or no answer being `MicrophoneError::Refused` and
  a system that couldn't be asked `InputNotOpened` with its text.
- `platform/media_engine.rs`: the camera's frames go to the track's
  `NativeVideoSource` and to the person's own picture; each remote video
  track gets a `NativeVideoStream`; `Pictures` from the track events;
  `set_enabled` as pictures are drawn or not. A picture's newest frame is
  written into that picture's `VideoFeed`: a pixel buffer when the frame
  has one in the format GPUI draws, otherwise a GPUI `VideoFrame` wrapping
  libwebrtc's I420 buffer without a copy.
- macOS: `Info.plist` gains `NSCameraUsageDescription` (the design
  system's sentence). Access goes through `macos-privacy`, as the
  microphone's does.
- Linux: the camera portal and PipeWire; the portal asks the person the
  first time the camera is turned on. A camera that gives only MJPEG or
  UYVY isn't captured (cards 10639003824 and 10651044069).
- The bridge carries the engine's `PictureFrames` beside the core
  (`Bridge::start(config, frames)`, `Bridge::picture_frames()`): the shell
  asks it for a picture's `VideoFeed` by `PictureId`, and tells it which
  pictures the pane draws (the cameras and the share on the stage while
  the call's voice channel is the open room, none otherwise) so the
  backend stops sending the rest. A picture that starts while it isn't
  drawn is switched off as it is subscribed. A picture that stops being
  drawn shows nothing, and frames of it still on their way aren't
  decoded, so it starts from a keyframe when it is drawn again. Which share is on the stage
  is decided in one place (`voice_pane::staged`), for the pane and for
  what is received.
- `ui/video.rs`: `VideoFeed`, a handle a producer writes its newest frame
  into from any thread, and `Video`, the element that draws a feed with
  `surface(frame)` and redraws when a frame arrives. Neither knows about
  calls (Chris, 2026-12-24: "It should be trivial to render video streams
  for other use cases in the future."): a later source of frames draws by
  writing into a feed.
- `ui/`: the components the wires name; the video tile is a `Video` with
  the call's marks over it. `VideoGrid::tiles(tiles, column)` draws
  everyone's cameras and `VideoGrid::stage(share, column)` a share, so the
  two can't be given together; a tile's place (`TilePlace::{Grid, Column,
  Stage}`) picks its size, ring and marks. The grid takes `VideoTile`s
  and each tile runs its own right-click. `Text::lead(icon)` draws the
  icon before a title, and `Segmented` holds what each option stands for
  and reports that when one is chosen.
  `ui/icon.rs` names every icon Loaf draws and each ships in the app's
  assets; a test loads each one, and the lint refuses the kit's own names.
- `ui/call_section.rs`: `CallControls::new(microphone, camera)` with a
  builder per handler (`on_mute`, `on_camera`, `on_settings`, `on_leave`)
  and `settings(SettingsControl::{PanelClosed, PanelOpen})`, the shape
  the branch below gave the controls. A `VideoTile` and a person in the
  column take a `VoiceMark`, as an avatar does.
- `features/shell/`: the camera control, the camera picker in the panel,
  the grid in the voice pane, the banners; drawn from `pictures()`,
  `voices()`, the call's `camera` and `cameras()`. The panel's selects
  report the row chosen, and the panel keeps each row's `DeviceName` or
  `CameraId`. The cameras are read off the main thread with the audio
  devices each time the panel lists them.
- `messages.rs`: every new word, and one sentence per new error.
  The settings control's label changes from "audio settings" to "call
  settings" here (`AUDIO_SETTINGS`, and the element id `ui/call_section.rs`
  and its tests look up): PR 48 leaves it to this slice.

## Tests

- **Fork:** frame validation; naga validation of the wgpu shaders; on
  macOS, both renderers draw colour-bar frames that are read back.
- **Core, on `MatrixMockServer` with `FakeMediaEngine`:** turning the
  camera on starts it on the own backend, and in an encrypted call only
  after the key went out; off stops it; each `CameraUnsent` leaves the
  call connected, the camera off with the reason in it and one event on
  `camera_failures()`; the same failure twice is two events; a camera
  that is off takes no failure; turned on while the own backend is down
  it fails each time, and one waiting for that backend is off when the
  connection fails; leaving stops the camera; a connection that drops and
  comes back keeps the camera on; `pictures` names each person's camera and screen share
  from the connections' identities, the own one marked; a share's level
  reaches the engine apart from its person's volume; the
  chosen camera reaches the engine and survives a restart of the session.
- **Desktop, adapter:** the conversions between LiveKit's and the port's
  types; a picture is received only while it is drawn, one that starts
  undrawn included; a capture that stops says why, and one whose thread
  ended has stopped; macOS's answers as `Access`; each AVFoundation
  failure as its `CameraError`. On Linux: the portal's answers as
  `Access`; the registry's camera nodes as the list; a camera's NV12 and
  YUY2 frames to a packed NV12 picture, odd sizes and padded rows
  included; a node's end and each PipeWire failure as its `CameraError`.
- **Desktop, pure:** the grid's column count and tile size for a pane and
  a number of tiles.
- **Desktop, `TestAppContext`, fake engine:** the camera control's three
  states; the picker lists and chooses; the grid replaces the People grid
  when a picture exists and goes back when none does; people without
  video are in the column; a share takes the stage; each tile's popover
  has its parts and fill or fit changes the tile; each failure shows its
  banner and leaves the control off, the same one twice, a camera that
  stops mid-call and the own backend being down included; pictures are
  received only while the pane draws them, through real subscriptions.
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
- H.264 from a hardware encoder, one layer
  (`2026-12-27-hardware-video-codecs-design.md`).
- Pictures nobody draws are switched off at the backend.
- The camera is asked for 1280 by 720 at 30 frames a second.
- A person shows once; their picture is their first device's, and this
  device's own camera wins for the account's own person.
- The camera fails at once with the banner when the own backend is down;
  it waits only while that backend's first connection is under way.
- A share's sound level is kept until the call ends and no longer follows
  the sharer's own volume.
- "No camera" and a camera that failed are separate errors in the port
  and in core, and each way a camera fails is its own `CameraError`.
- Why the camera wasn't seen is forgotten when it is turned on again;
  each failure is an event as well, so the same one twice shows twice.
- Listing the cameras can't fail.
- One popover at a time in the shell.
- The starting camera's control is labelled "turn camera off".
- A video track that doesn't say what it is is taken for a camera; a
  muted video track is no picture.
- After a reconnect that didn't republish the camera, the camera is
  reported not sent, so the control goes back to off.
