# Sharing your screen in a call, on Linux

Date: 2026-12-27
Status: approved by Chris 2026-12-27; built 2026-12-29, not yet run on a
Linux desktop (see "Built, and what no machine has run yet")
Plan: [screen share on Linux](../plans/2026-12-27-screen-share-linux.md)
Stacked on: `claude/hardware-video-codecs` (PR 56)
Wires and component specs: the ones the macOS share was built from
([sharing your screen on macOS](2026-12-25-screen-share-macos-design.md));
nothing new is drawn
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10638000692
Builds on: [sharing your screen on macOS](2026-12-25-screen-share-macos-design.md),
[the camera on hardware codecs](2026-12-27-hardware-video-codecs-design.md)

## Why

Someone in a call on Linux sees other people's shares and can't send one:
the share control is there, disabled. Chris: "The next agent will do linux
wayland screensharing." This slice lets a person on Linux under Wayland
share a screen or a window, change what is shared, and stop, with the
core interface and the UI the macOS share already has.

## Goals

- A person in a call on Linux under Wayland shares a screen or a window,
  picked in the desktop's own picker; the others receive it, in encrypted
  calls too.
- The share's sound is sent with it: all sound the machine plays except
  Loaf's own.
- The person changes what is shared without stopping, changes resolution
  and frame rate, and stops.
- The picture is encoded in hardware where the machine can, and on a
  VA-API machine never leaves the GPU between the desktop and the encoder.
- Everything works inside the Flatpak sandbox with the permissions named
  under "Flatpak".
- The portal and PipeWire code is usable by the camera portal session as
  it is.

## Non-goals

- Sharing under X11 without a ScreenCast portal, and from Windows.
- The sound of only the shared window's app (Chris, 2026-12-26, after the
  findings under "Sound": "We're going to retreat from this stupid
  battle. Share all audio except loaf's.").
- A picker Loaf draws; patches to desktops' portals.
- The camera through the camera portal: its own session.
- A Flatpak manifest: this repository has none yet.
- Moving the macOS share's encoder (PR 56's spec, "The screen share").
- Any new screen, control or wire.

## Anti-goals

- A share that is captured while the app says it is off.
- A message when the person ended the share themself, by any route.
- A codec that runs in software on a machine whose hardware can do it.
- A per-frame copy or conversion that isn't needed. The ones that stay
  are under "Copies per frame".
- `unsafe` or C of ours, and C++ beyond the keyframe report Chris allowed
  in the fork (2026-12-27).
- A timer, retry or queue of ours over what the portal, PipeWire or
  LiveKit runs.
- A portal, PipeWire, LiveKit, GPUI or kodecs type in core's public API.

## What sharing takes on Linux

Read in source 2026-12-26 and 2026-12-27; nothing here has been run. The
inventory in full is `screenshare-wayland-findings.md` in the shared notes
folder.

### What is already there

- Core and the UI are the macOS share's, unchanged: `Calls::share_screen`
  and the rest, `ShareState`, `NotShared`, the port, the control, the
  share settings panel, the banners, the own share on the stage.
- The seam is `platform/screen_capture.rs`: `ScreenCapture::{pick,
  pick_again, set_quality, stop}`, `ScreenFrame`, `CaptureEvent::{Sized,
  Frame, Sound, Ended}`, `CaptureEnd::{ByPerson, Failed}`. Its Linux
  module is a stub that ends with `ShareError::Unavailable`.
- `ashpd` 0.13.13, in the build: its `screencast` feature (no new crate)
  has the ScreenCast portal whole: source types, cursor modes, a closed
  picker (`ResponseError::Cancelled`) apart from a failure, the session's
  `Closed` signal, and the PipeWire connection as a file descriptor.
- `kodecs-pipewire` 0.3.1, in Loaf's kodecs fork at the pinned commit: a
  safe PipeWire client that loads `libpipewire-0.3.so.0` at run time and
  needs no headers to build. Streams with format negotiation, buffers kept
  as a lease on their descriptors (GPU buffers included), the registry,
  and `create_object` for links.
- `kodecs-vaapi`, in the build: `dmabuf::DmaBuf` imports a GPU buffer some
  other API made as a VA-API surface, packed RGB included;
  `vpp::Processor` converts a surface to NV12 and scales it on the GPU and
  exports the result.
- `loaf-codecs`: `Encoder` (H.264: VA-API, then NVENC, then software), and
  the camera's adapter that sends its frames pre-encoded
  (`media_engine/camera_encoder.rs`).
- The wgpu renderer draws NV12 from a GPU buffer and from memory
  (PR 56).

### What is missing

- The portal session, the PipeWire video stream and the PipeWire sound
  capture.
- In `loaf-codecs`: a captured picture that is a GPU buffer, and its
  conversion and scaling on the GPU.
- The Linux share sent pre-encoded; `media_engine/share.rs` publishes raw
  frames for libwebrtc to encode, which on Linux has no hardware encoder.
- Linux's failures and their sentences: every `ShareError::Failed`
  sentence says "macOS".

## Approaches

### Capture

1. **The portal through `ashpd`, frames through `kodecs-pipewire`, in
   `loaf-desktop` (picked by Chris, 2026-12-27).** Frames arrive only when
   the content changes, as GPU buffers where the machine can use them. A
   closed picker and a share stopped from the desktop are told apart from
   failures. All safe Rust, and no build package.
2. **WebRTC's `DesktopCapturer`, already in the fork.** A copy and a
   conversion in memory per frame, polled by a timer of ours, no sound,
   and a closed picker reported as a failure.
3. **Wayland's capture protocols, without the portal.** Not on GNOME,
   hidden from sandboxed apps on the desktops that have them, and Loaf
   would draw the picker.

### Sound

The ScreenCast portal carries no sound, and no portal does. Chris,
2026-12-26: Loaf hooks the PipeWire graph itself ("We will be shipping out
own hook into the pipewire graph"), and a Flatpak permission is fine where
no portal exists ("I don't recall saying we needed to avoid broad
permissions. But if a portal exists for what we want I'd rather use
that.").

Which sound: the portal doesn't say which app a picked window belongs to.
Read in each desktop's source: KDE names the app in the screencast node's
name; Hyprland, Umbriel and GNOME give nothing; none gives a process id.
So a window share's sound can't follow its window. Picked by Chris,
2026-12-26: all sound except Loaf's, for a window as for a screen.

### Encoding

The Linux share is encoded in hardware. Software encodes only where no
hardware can.

1. **`loaf-codecs`, pre-encoded (Chris's rule, 2026-12-27: hardware encode
   and decode by default, software where the machine can't).** The
   encoder is VA-API on Intel and AMD and NVENC on NVIDIA.
2. **libwebrtc's encoders**, as the macOS share. Rejected: the Linux build
   of libwebrtc has no hardware encoder, so every share would be encoded
   in software.

The two cases where the software H.264 encoder runs:

- **The machine has no hardware H.264 encoder** (no VA-API and no NVENC,
  or neither opens). The share is still sent.
- **The content is larger than the machine's hardware encoder takes**, and
  the person chose "source". Source stays source and the software encoder
  takes it (picked by Chris, 2026-12-27, as on macOS). A 3840 by 2160
  screen fits the usual hardware limit; 5120 pixels across does not. The
  real limit of Chris's card is read from VA-API in the spike, and how
  fast `kodecs-h264` encodes a picture that large is measured there; both
  numbers go to Chris before anything is built on them.

`Encoder::open` already works this way: a backend that isn't there or
refuses the size is skipped, and the log names the backend in use.

## How a frame moves

The capture asks PipeWire for GPU buffers when `loaf-codecs` can convert
them on this machine, and for buffers in memory otherwise.

| Machine | Capture to encoder | The sharer's own view |
|---|---|---|
| VA-API encodes (Intel, AMD) | the desktop's GPU buffer is imported into VA-API and converted to NV12 and scaled to the chosen resolution on the GPU (`vpp::Processor::resize`); the encoder takes that GPU buffer (`submit_dmabuf`) | the same NV12 GPU buffer, imported and drawn |
| NVENC | BGRx in PipeWire's mapped buffer is converted to NV12 in memory, then uploaded to the encoder | the same NV12 picture, uploaded |
| No hardware encoder | the same conversion, then software H.264 | the same NV12 picture, uploaded |

- The GPU's converter is opened on the stream's thread before the stream
  connects, so a machine without one (NVIDIA, no GPU) is asked for
  buffers in memory from the start. If a GPU buffer then can't be
  imported or converted, the stream is negotiated again for buffers in
  memory and the share goes on; the reason is logged once.
- Content with an odd side loses its last column or row: an encoder takes
  even sides, and leaving one line out keeps every other pixel where it
  was. Nothing is scaled for it.
- On the paths in memory, a resolution below the content's size is
  scaled after the conversion by libwebrtc's `NV12Buffer::scale` (libyuv),
  which the fork already has. Nothing new is bound.
- The sharer sees what is sent: the picture at the chosen resolution.

### A screen that isn't changing

PipeWire sends no frame while the content is still, and the fork tells the
app that a keyframe is wanted only as a frame goes through it
(`take_keyframe_request`, read once per frame by the camera's adapter). So
someone who joins while the shared screen is still, or who lost the last
frame, asks for a keyframe and nothing answers until the content changes.
On macOS libwebrtc's own encoder answers. On Linux the share keeps its
newest picture (the converted NV12, one GPU buffer or one picture in
memory) to encode again as a keyframe, and the fork reports when one is
wanted (Chris, 2026-12-27: "Yes, C++ in the fork"; chosen over a timer of
ours and over a keyframe only when someone subscribes).

Run on the Mac, 2026-12-27, in the fork's own loopback tests:

- As the fork is, a keyframe asked for while nothing is captured is never
  seen: the request is raised in the pass-through encoder
  (`webrtc-sys/src/passthrough_video_encoder.cpp`), which runs only when
  libwebrtc hands it a frame, and a pre-encoded source is not made as a
  screen share.
- With the source made as a screen share that reports a lowest frame rate
  of zero, libwebrtc hands the last frame over again when a keyframe is
  asked for, and once a second while nothing changes (its zero-hertz
  mode), and the request is seen. The fork's 19 loopback tests pass with
  it, run one at a time.

The change in the fork, all on the pre-encoded path:

- A pre-encoded source can be made as a screen share
  (`NativeVideoSource::new_encoded_screen`), which reports those frame
  rates. The camera's source stays as it is.
- The pass-through encoder sends nothing for a frame handed over again
  (the same stream and sequence number as the last), and keeps its chain;
  when a keyframe is asked for with it, the request is raised.
- The source holds a callback the encoder calls when it raises a request;
  Rust sets it (`on_keyframe_request`). The share's encoder thread waits
  on pictures and on that report.

- What a share captures before anything takes its frames is lost: the
  track is published once the first frame is captured, and libwebrtc
  attaches to the source some time after. libwebrtc asks a zero-hertz
  source for a frame until it has one (`RequestRefreshFrame`); the
  source answers with the same report, and the newest picture is encoded
  again. Without it a share of a still screen was never seen by the
  others.

Built as fork commits `461a4b22` and `cb05c1b3` on `loaf/keyframe-report`;
the fork's 87 `libwebrtc` tests pass with them, run one at a time.

About 60 lines of C++ and its bridge. In zero-hertz mode libwebrtc holds
each frame for one frame's time at the highest frame rate the source
reports before encoding it; the source reports 60, so a share's frame is
sent up to 17 ms later than the camera's would be.

### Copies per frame

| Path | Copies and conversions of ours |
|---|---|
| The share to the encoder, VA-API | none on the CPU: import, conversion and scaling happen on the GPU. The encoder reads whole 16-row blocks, so it encodes the converted buffer in place at 720, 1440 and 2160 rows, and blits it once more on the GPU at 1080 |
| The share to the sharer's own screen, VA-API | none: the converted GPU buffer is drawn |
| The share to the encoder, NVENC | one conversion (BGRx to NV12), one upload |
| The share to the software encoder | the same conversion, one pass splitting the chroma pairs (as the camera's) |
| The share to the sharer's own screen, in memory | one upload of the same NV12 picture |
| A picture larger than VA-API encodes, on a VA-API machine | converted on the GPU, then one download for the software encoder |
| Below the content's size, in memory | one more pass to scale, after the conversion |
| The share's sound | one copy per 10 ms from PipeWire's buffer into the track; PipeWire mixes and converts to the format asked for |
| A screen that isn't changing | nothing: PipeWire sends no frame |

## What the user sees

The wires are the macOS share's. What differs on Linux:

- **The picker** is the desktop's own, from its portal. It offers screens
  and windows, as many kinds as the desktop's portal has.
- **Closing the picker without picking** leaves the share off, with no
  message.
- **The cursor** shows in the share where the desktop's portal can draw
  it in.
- **The sound** is everything the machine plays except Loaf's own, for a
  window too. On a machine where it can't be captured (no PipeWire sound
  server, or a Flatpak without the permission below) the share goes out
  with its picture and no sound, and the log says why (picked by Chris,
  2026-12-27).
- **"share something else"** opens the desktop's picker again; what is
  picked replaces the content, the share going on. Closing that picker
  leaves the share as it was.
  The portal can't ask again within a session, so a second session runs
  beside the first until its pick is captured, then the first is closed;
  the desktop may show two sharing indicators for that moment.
- **Ending**: the control's "stop sharing", leaving the call, stopping
  from the desktop's own sharing indicator, and the shared window closing
  each end the share with no message.
  What marks each: the portal session's `Closed` signal, and a video
  stream that ends or loses its node with no error, are the person's
  doing; a stream that reports an error is a failure and shows its
  sentence. What Chris's desktop reports when a shared window closes is
  read in the spike; a desktop that reports it as a stream error would
  show "screen share stopped" until its case is added.
- **Resolution and frame rate** apply to a running share at once, as on
  macOS.
- **The share control** is enabled on Linux. On a session with no
  ScreenCast portal, pressing it shows the banner below (this doc's call:
  whether a portal is there is known only by asking it).

### The sentences

Under "screen share didn't start" or "screen share stopped", as core says
which. Each is one line and carries the cause whole. This doc's proposals,
for Chris to change:

| When | Sentence |
|---|---|
| The session has no ScreenCast portal | "This desktop has no screen share portal (org.freedesktop.portal.ScreenCast)." |
| The portal fails while asking what to share | "The desktop's portal couldn't show the screen picker: {text}." |
| The portal fails starting what was picked | "The desktop's portal couldn't start the screen capture: {text}." |
| PipeWire can't be loaded or connected to | "PipeWire couldn't be reached for the screen capture: {text}." |
| The video stream fails | "PipeWire stopped the screen capture: {text}." |
| Every encoder failed, software included | "The screen share's video can't be encoded: {error}." |

The macOS sentences stay as they are, on macOS.

## Core

The API, the states and the port are unchanged. `ShareError` gains what
Linux fails with, each its own variant, since a caller words each
differently:

| Variant | When |
|---|---|
| `NoPortal` | the session bus has no ScreenCast portal |
| `Portal { step, text }` | the portal failed at `PortalStep::{Pick, Start}`, with its error whole |
| `PipeWire { step, text }` | PipeWire failed at `PipeWireStep::{Connect, Capture}`, with its error whole |
| `NotEncoded { text }` | no encoder took the picture, software included |

`Failed { step, domain, code, text }` stays macOS's: a portal or PipeWire
error has no domain and code to put in it, and `ShareStep` names what
macOS was doing, so the portal and PipeWire each have their own steps. `Unavailable` stays for a
system with no capture at all, which Linux no longer is.

## Desktop

- `platform/pipewire_video.rs` (Linux): the part the camera portal session
  reuses. `NodeVideo::start`, given a PipeWire connection's file
  descriptor, a node id and a frame rate, runs a PipeWire loop on its own
  thread and hands each frame and then the node's end to a callback on
  that thread. The callback is made on that thread before the stream
  connects, with the buffers to ask for (GPU buffers with their
  modifiers, or memory). A frame is a GPU buffer (`loaf_codecs::GpuPicture`, its
  descriptor duplicated) or packed RGB lent from PipeWire's mapped buffer
  for the length of the call: a kept buffer carries its descriptors and
  not its mapped bytes, so a frame in memory is read where it arrives.
  The callback's answer can ask the stream to negotiate again for buffers
  in memory. It knows nothing of screens.
- `platform/screen_capture/linux.rs`: the capture, a task that runs the
  picker, the stream above and the sound below behind the same
  `ScreenCapture` and `CaptureEvent` the macOS module has. `set_quality`
  sets the stream's largest frame rate (a PipeWire format update) and the
  size pictures are converted to. The three parts sit behind one private
  trait, so the task's behaviour is tested over a desktop the tests drive.
- `platform/screen_capture/linux/portal.rs`: one ScreenCast session per
  pick: screens and windows, one source, the cursor drawn in, nothing
  remembered. It gives the node, the PipeWire connection and a session
  that says when the desktop closed it and is closed when dropped.
- `platform/screen_capture/linux/picture.rs`: a frame made into the
  picture that is sent and shown, at the chosen resolution: converted and
  scaled on the GPU, or converted and scaled in memory. The GPU converter
  is opened on the frame's thread before the stream connects, and says
  which buffers the stream asks for.
- `platform/screen_capture/linux/sound.rs`: a PipeWire connection to the
  session's own socket, a capture stream of ours that connects to nothing
  by itself (48 kHz, 2 channels, 16-bit), and a link from each playback
  stream's ports to it (left to left, right to right, a single channel to
  both), made as playback streams appear in the registry and for as long
  as the share runs. Loaf's own playback streams are left out: each
  playback node and each client is asked for its properties, and a node
  is Loaf's when the process it names is this one, by
  `application.process.id` and, where both name one,
  `application.process.binary`. A node that plays through `PipeWire`'s
  Pulse server names its process itself; one that plays through
  `PipeWire` directly or ALSA names none, and its client (`client.id`)
  does, so such a node is linked once its client has answered. Inside a
  Flatpak sandbox the id is the sandbox's own count, which another
  sandboxed app's process can share; the program's name tells them
  apart. A playback node that names a `node.link-group` is the output
  half of a loopback, a filter chain or an echo canceller: it plays again
  what another app played, which the share already carries, or what a
  microphone hears, and is not linked. (Checked on `PipeWire` 1.0.5 with
  WirePlumber: apps playing through Pulse, `PipeWire` and ALSA are
  linked; `module-loopback`, a filter-chain sink and `module-echo-cancel`
  are not; EasyEffects makes no playback node of its own.) Sound is handed
  on 10 ms at a time, as the macOS capture hands it. A capture with no
  sound says so (`CaptureEvent::NoSound`, Linux only) before it says it
  is captured, and the share then publishes no sound track.
- `media_engine/share.rs`: the sound's track, the switch, the started
  share and its stop stay shared. The picture is sent by platform:
  `share/macos.rs` as before; `share/linux.rs` pre-encoded through
  `loaf_codecs::Encoder` on a thread of its own, by the adapter the
  camera uses (`picture_encoder.rs`, renamed from `camera_encoder.rs`).
  The encoder follows each picture's size by itself, so a new pick or
  another resolution publishes nothing again. Another frame rate opens
  an encoder for it on the same thread, after the picture being encoded,
  which begins with the newest picture as a keyframe and keeps the
  bitrate LiveKit last asked for. The thread keeps one waiting picture,
  the newest: a picture that arrives while the encoder is busy takes the
  place of one that still waits, so a screen that goes still is sent as
  it last was.
- `messages.rs`: the sentences above.
- `Cargo.toml`: `ashpd`'s `screencast` feature and `kodecs-pipewire` at
  the kodecs fork's pinned commit (Chris, 2026-12-27: "Take all four
  picks").

## `loaf-codecs`

- `GpuPicture` is a GPU buffer as the desktop hands one over: its
  descriptor, format, modifier, one to four planes and size.
  `CapturedPicture` gains, on Linux, the NV12 GPU picture the converter
  makes of one (`GpuNv12`), which the VA-API encoder takes as a GPU buffer
  and falls back to reading into memory when the driver refuses it.
- A converter (`GpuConverter`, in `linux/vaapi_converter.rs`): `open()` succeeds on a
  machine whose VA-API converts; `convert(gpu_buffer, size)` gives the
  NV12 GPU picture PR 56's decoder already gives (`GpuNv12Picture`), which
  the renderer draws and the VA-API encoder takes as a GPU buffer. NVENC
  and the software encoder, given one, read it back.
- The conversion in memory is not the crate's: `loaf-desktop` converts
  the desktop's packed RGB layouts to NV12 with the fork's
  `yuv_helper::argb_to_nv12` and `abgr_to_nv12`, where the camera's
  conversion already is, and hands the crate the packed `Nv12Picture` its
  encoders take.
- The crate still knows nothing of LiveKit, GPUI, the portal or PipeWire:
  the capture turns PipeWire's buffer into the crate's GPU picture.

## Flatpak

There is no manifest yet. What it must carry for the share, beside what
PR 56's spec lists:

- The ScreenCast portal needs no permission.
- The picture's PipeWire connection is the one the portal hands over.
- The sound needs the session's own PipeWire socket:
  `--filesystem=xdg-run/pipewire-0`. Without it the share has no sound.
- `libpipewire-0.3.so.0` is in the freedesktop runtime.
- None of this is run inside a sandbox in this slice: there is no
  manifest, and the hands-on pass is the plain build, as PR 56's was. That
  a sandboxed Loaf may link other apps' sound with that permission, and
  tells its own streams apart there, is checked when the manifest is
  written. Links PipeWire refuses give the same outcome as no permission:
  the share has no sound, and the log says why.

## Build and CI

- No new system package: `kodecs-pipewire` builds without PipeWire's
  headers, and `ashpd`'s feature adds no crate.
- Asked of Chris before each happens: every push (the fork's included),
  moving the fork's pin, and any change to the kodecs fork if the spike
  shows one is needed.

## Tests

- **Core, on `MatrixMockServer` with `FakeMediaEngine`:** each new
  `ShareError` leaves the call connected and the share off with its
  reason; the rest is the macOS share's.
- **Desktop, in CI (no Wayland, no GPU):** the portal's answers as "ended
  by the person" or their `ShareError` (a cancelled picker, a closed
  session, a missing portal, a failure with its text); a PipeWire stream's
  states and errors the same way; which playback streams are linked and
  that Loaf's own are not, from a list of nodes; sound of any buffer length
  handed on in 10 ms pieces; BGRx and the other layouts converted to NV12
  against known pictures; the encoder adapter serving the share (keyframe
  and bitrate requests reach the encoder, a new size reopens it).
- **`mise run test:vaapi`, on the AMD machine:** a GPU buffer in the
  desktop's layout converted and scaled to NV12 and encoded, the result
  decoded and compared with its source.
- **Desktop, `TestAppContext`, fake engine:** each new failure shows its
  sentence under the banner core's state calls for. That the control is
  enabled on Linux is one constant, which no test reads back.
- No test checks a label or a sentence against its own literal.

### In Chris's hands, once, at the end (AMD machine, plain build)

1. Share a screen in a call; another client sees and hears it. The log
   names VA-API as the encoder and the GPU path as the capture.
2. Share a window; "share something else" to another; close the picker on
   a third try and the share stays.
3. Stop by each route: the control, the desktop's indicator, closing the
   shared window, leaving the call. No message for any.
4. Each resolution and frame rate, on a running share.
5. Loaf's own call sound is not in the share; music from another app is.
6. An encrypted call. Camera and share together.

NVENC ships without having run on our hardware; the log line naming the
backend is what a field report carries.

## Built, and what no machine has run yet

Built 2026-12-29. The spike on the AMD machine did not happen: it could
not be reached, and Chris said to build first and test after ("Get it
built, we'll test once you're done."). The Linux code was compiled and
its tests run in an Ubuntu 24.04 container on the Mac, which has no GPU,
no PipeWire and no portal. So these are still as read in source, and are
what the hands-on pass below checks first:

- That the desktop's GPU buffers import into VA-API with the modifiers
  offered. The stream offers `DRM_FORMAT_MOD_INVALID` and linear; a
  desktop that takes neither gives buffers in memory.
- The largest picture the card's VA-API encodes, and how fast the software
  encoder takes a larger one.
- What the desktop reports when a shared window closes.
- Which way Loaf's own call sound reaches `PipeWire` (Pulse, ALSA or
  directly), and that it is left out of a share, in the Flatpak and out
  of it; and that a sandboxed Loaf is shown the other clients.
- That a buffer negotiated with `DRM_FORMAT_MOD_INVALID` imports to the
  right picture, not only without error.
- That the keyframe answering libwebrtc's first request reaches the
  others when the share is the connection's first track.
- The three GPU tests of `GpuConverter` (`#[ignore = "needs a GPU"]`).

Colour (2026-12-30): the share is BT.709 in limited range, and says so.
The desktop's frames are RGB, so the conversion is where the colour is
made: on the GPU the VA-API converter is given BT.709 limited as its
output, and in memory the `yuv` crate (`bgra_to_yuv_nv12`,
`rgba_to_yuv_nv12`) writes the same. Both build their picture with that
`Colour`, the encoder writes it into the stream, and the self-view draws
from it. The first build converted in memory with libyuv's `ARGBToNV12`,
which writes BT.601, while the stream and the draw said BT.709; the `yuv`
dependency (`=0.8.24`, Linux only) replaced it. The codec spec's Colour
section has the types.

What the build settled that this doc had left open:

- A GPU buffer whose visible part doesn't start at its corner takes
  buffers in memory, as one that can't be imported does.
- The picker is shown with no parent window.
- A resolution chosen while the screen is still shows with the next
  frame: PipeWire sends none until the content changes, and the frame it
  sent last is the desktop's again by then.
- A share starts at 1.5, 3, 5 or 8 Mbps for pictures up to 720, 1080 and
  1440 rows and above, times 0.6 at 15 frames a second and 1.5 at 60,
  until LiveKit's first target.

## Order of the work

One plan. The fork's keyframe report first, on the Mac, where its tests
run. A spike on the AMD machine was to follow; it was skipped (see
above). Then the sentences and core's failures, `loaf-codecs`, the
stream, the portal, the capture and the adapter, and the sound.

## Left to the builder

- Module layout and private names.
- How the PipeWire thread hands frames and sound across.
- The share's starting bitrate for each resolution and frame rate (the
  macOS doc's numbers, until LiveKit's targets replace them).

## Calls made while writing this

Marked so Chris can overrule them:

- The share control is enabled on every Linux session; one with no portal
  says so when pressed.
- The sentences in the table above.
- The new `ShareError` variants.
- A GPU buffer that can't be imported falls back to buffers in memory for
  that share, logged once.
- The sharer's own view shows the picture at the chosen resolution.
- The portal is asked for screens and windows, one source, the cursor
  drawn in, and nothing is remembered between shares.
- "share something else" runs a second portal session beside the first
  until its pick is captured.
- A session's `Closed` and a stream that ends with no error are the
  person's doing; a stream error is a failure.
- The sandbox is not checked in this slice.

