# Sharing your screen in a call, on Xorg

Date: 2026-12-29
Status: approved by Chris 2026-12-29
Stacked on: `claude/webcam-uyvy` (PR 62)
Wires: the Loaf Chat wires for screen share on Xorg
(https://claude.ai/artifact/NcdXDWesqxiXfPYmUb3MrV), version
1798655630-52ce: 1798588424-10ca less the dropped "Loaf is on the shared
screen" panel; boards approved by Chris 2026-12-29: Picker: screens and
windows; Picker: loading, no windows; Share settings on Linux; Controls,
stage tiles, banners; Component spec: Picker, new settings rows; each
light and dark
Builds on: [sharing your screen on macOS](2026-12-25-screen-share-macos-design.md),
[hardware video codecs](2026-12-27-hardware-video-codecs-design.md)

## Why

On Linux the share control is disabled: `platform/screen_capture/linux.rs`
reports `ScreenSharing::Unavailable`. This slice lets someone on Xorg share
a monitor or a window, with the capture, encode and send done on the GPU
and no copy of a frame through the CPU. Chris: "Our core concern here is
efficient capture, and ensuring hardware encode/decode works with zero
copy." and "This is something that needs to be done correctly, not just
'good enough'."

## Goals

- A person in a call on Xorg shares a monitor, a window, or whichever
  window has the focus, picked in a picker Loaf draws.
- No frame is copied through the CPU on the way to the encoder or to the
  sharer's own screen.
- Nothing is captured or encoded while the shared content doesn't change,
  past one repeat a second.
- The person picks resolution and frame rate (as on macOS), whether the
  cursor shows, and whether the desktop's sound is sent.
- The person pauses and resumes a share; the others see it paused. Pause
  is in core, so macOS has it too.
- Where the machine can't share this way, the control says what is
  missing.

## Non-goals

- Wayland: its own design, through the portal and PipeWire.
- X servers without glamor (NVIDIA's driver among them) and machines
  without a VA-API H.264 encoder with video processing: the control stays
  disabled with the reason. Chris, 2026-12-29: "Zero-copy only. I can't
  test nvidia shit anyway. We'll add it when and if we need it."
- A bitrate setting: the bitrate follows resolution and frame rate, and
  LiveKit's bandwidth estimate lowers it on a weak link.
- Codecs other than H.264.
- Anything the wires don't draw.

## Anti-goals

- A frame read back to the CPU, converted on the CPU, or encoded in
  software.
- A share that is captured or sent while the app says it is off or paused.
- A message when the person ended the share themself, by any route,
  closing the shared window included.
- `unsafe` outside `loaf-codecs`' existing VA-API module.
- An X11, DRM or VA-API type in core's public API.

## Constraints

- `CLAUDE.md`'s design rules, `docs/rust-style.md`, the workspace lints.
- `x11rb` 0.13.2, already in the tree through GPUI with `dri3`, `randr`,
  `render`, `sync` and `xfixes`; `composite` and `damage` are added.
- `kodecs-vaapi` at the commit `loaf-codecs` pins. No new C or C++.
- The X11 and Wayland builds stay independent: the capture lives behind
  the `x11` feature and needs nothing from Wayland.

## What the machine gives

Read 2026-12-29 on Chris's machine (Gentoo, i3, RX 9070 XT):

- X.Org 1.21.1.26 with the amdgpu driver and glamor; DRI3, Present,
  COMPOSITE, DAMAGE, XFIXES, RENDER, RANDR 1.6, SYNC and MIT-SHM. picom
  composites with GLX.
- Two monitors: DisplayPort-1, 3840 × 2160 at +0+1000, and DisplayPort-2,
  2160 × 3840 at +3840+0.
- VA-API on Mesa radeonsi: H.264, HEVC and AV1 encode and
  `VAEntrypointVideoProc`, on `/dev/dri/renderD128`.
- `kodecs-vaapi`'s `Encoder::submit_dmabuf` takes an RGB DMA-BUF
  (XRGB/ARGB/XBGR/ABGR), converts it to NV12 and scales it on the GPU's
  video processor, and encodes it. It "does not wait on producer fences":
  the frame is finished before it is handed over.
- The receive side is already zero-copy: VA-API decodes to a DMA-BUF that
  `vendor/gpui-pre-wgpu/src/wgpu_video.rs` imports as Vulkan textures.

Elsewhere: libwebrtc's X11 capturer (in the fork, unused) and LiveKit's
VA-API encoder both copy each frame through the CPU. OBS's xcomposite
source and gpu-screen-recorder bind X pixmaps on the GPU, as this design
does.

## Capture

### A monitor

1. Loaf opens its own X connection for the capture, apart from GPUI's,
   and asks DRI3 `Open` for the server's GPU. The availability check, the
   encoder and the preview all use that GPU's render node, so on a
   machine with two GPUs the buffer is read where it lives.
2. On start it makes a pixmap the size of the monitor and exports it once
   with DRI3 `BuffersFromPixmap`: one DMA-BUF, XRGB8888, with the
   modifier the server reports.
3. For each frame it copies the monitor's rectangle of the root window
   into that pixmap with RENDER `Composite` (`Src`, subwindow mode
   `IncludeInferiors`), the same copy a window share makes. glamor does
   the copy on the GPU.
4. With "show cursor" on, it draws the cursor into the pixmap with RENDER
   `Composite`, from the XFixes cursor image (refetched on
   `CursorNotify`) at the pointer's position.
5. It triggers a SYNC fence made on the pixmap and asks the server for
   its state, one round trip. Triggering the fence makes glamor flush the
   copy to the GPU; the kernel orders that GPU work before VA-API's read
   (implicit sync on amdgpu). Checked on this machine: 0 stale frames in
   600 with the fence, about 0.1 ms each; without it 3 in 10 frames were
   the one before.
6. It hands the pixmap's DMA-BUF to the encoder. `encode` returns once the
   video processor has read it, so the pixmap is written again only after.

### A window

Composite `RedirectWindow` (automatic) keeps the window's own picture
whatever covers it. Each frame, RENDER `Composite` copies it on the GPU
from a picture in the format of the window's visual (a 32-bit window is
converted to 24 bits) into the capture's own pixmap, the cursor is drawn
on top, and the SYNC fence is triggered, as for a monitor. The pixmap is
exported once per size.

The capture watches `StructureNotify` on the window and on its ancestor
among the root's children, the window manager's frame, since i3 hides a
window on another workspace by unmapping its frame. A `ConfigureNotify`
that changes the window's size is taken once the size has held 300 ms:
the pixmap is made again and the encoder reopens at the new size. A
window off screen (another i3 workspace, minimised) is not copied: the
others keep its last picture and the sharer is told (see below).
`DestroyNotify` ends the share quietly, as does any request the server
refuses because the window is gone.

### The focused window

The share follows `_NET_ACTIVE_WINDOW`: on each change it moves to the
newly focused window, unless that window is Loaf's own, or no window has
the focus, in which case the last window stays shared.

Loaf has the focus when the person picks, and i3 keeps no focus history,
so the share starts with the first window other than Loaf's to be
focused; until then it is starting and nothing is sent. A shared window
that is closed keeps its last picture, reported off screen, until
another window is focused. The share settings panel's title is the
shared window's title, with "follows the focused window" under it.

### When a frame is made

XDamage (`ReportNonEmpty`) on the monitor's root or the window, and cursor
moves when the cursor is shown (XInput raw motion, XFixes cursor changes),
wake the capture. With the cursor hidden those two aren't asked for, and
the pointer isn't looked up, so a moving mouse wakes nothing. Showing or
hiding it mid-share keeps the encoder and makes the next frame due at the
frame rate. A frame is made at most
at the chosen frame rate, and only after a change; with no change, the
last frame is sent again once a second, so late joiners and the call
server's keyframe requests get a picture. A keyframe request makes a frame
at once.

### The picker's pictures

Each monitor and each window on screen is drawn into a small pixmap by
the server (RENDER with a scaling transform) and read back as the picker
opens, then about once a second while it is open. A window off screen has
no picture, so it gets none. These pictures are the only CPU read of the screen,
and only while the picker is open.

## Encode and send

- `loaf-codecs` takes a GPU RGB picture on Linux; its VA-API backend calls
  `submit_dmabuf`.
- The encoder's size is the chosen resolution, aspect kept, even, never
  larger than the content. "source" is the content's own size.
- The hardware encoder stops at 4096 pixels a side. Content longer than
  that on a side has "source" disabled, with a tooltip (Chris, 2026-12-29:
  "Hide 'source' when too big"). A share on "source" whose window grows
  past it moves to 1440p.
- H.264 Constrained Baseline, one layer, a keyframe only when asked; the
  bitrate is the macOS table: 1.5 Mbit/s at 720p, 3 at 1080p, 5 at 1440p,
  8 at source, at 30 frames a second, 0.6 times that at 15 and 1.5 times
  at 60.
- The share is published through the pre-encoded path the camera uses
  (`NativeVideoSource::new_encoded`), as `TrackSource::Screenshare`. The
  capture's thread encodes each frame with the encoding step the camera's
  encoder thread uses (`platform/media_engine/video_encoder.rs`). macOS
  keeps its own path through libwebrtc and VideoToolbox.
- The sharer's own picture is a second video-processor pass of the copied
  picture to NV12 at the tile's size (at most 640×360, at most 30 a
  second), exported as a DMA-BUF and drawn by the same GPU path that draws
  received video.

## Copies per frame

| Path | Copies and conversions |
|---|---|
| The screen to the encoder | one GPU copy (root to pixmap) and the cursor drawn on the GPU; the video processor converts to NV12 and scales on the GPU |
| A window to the encoder | one GPU copy (its picture to the capture's pixmap, converted to 24 bits when it has alpha) and the cursor drawn on the GPU; the video processor converts to NV12 and scales on the GPU |
| The share to the sharer's own screen | none: the video processor's output is drawn |
| A screen that isn't changing | nothing, past one repeat a second |
| The picker | a small picture per source, read back about once a second while it is open |

## What the user sees

As the wires draw it:

- **The share control** is enabled where the machine can share. Where it
  can't, it is disabled and its tooltip names what is missing.
- **The picker** opens over the dimmed window, with screens (named by
  their RandR output, with size and place) and windows (the focused
  window first, then each top-level window with its icon and title).
  The first screen is picked; Enter or "share" shares the pick,
  double-click shares at once, Escape or "cancel" leaves the share off
  with nothing said. Loaf's own windows aren't listed.
- **Share settings** add "show cursor" (on by default), "share sound",
  and "pause"/"resume" to macOS's panel. All three are Xorg only, and
  "share sound" also needs the `pipewire` feature: macOS's capture
  always draws the cursor, sends its sound and can't pause. The
  panel's title is the window's title for a window share.
- **The shared window off screen**: a note in the panel, and "window not
  on screen" on the sharer's own tile.
- **Paused**: nothing is captured, encoded or sent; the share's tracks
  are muted. The sharer's and the others' tiles keep the last picture with
  a "paused" badge; someone who subscribes meanwhile sees an empty tile
  with it. Resuming sends a keyframe of what is shown then.
- **Ending**: the control, closing the shared window, and leaving the call
  each end the share with no message.
- **A share that fails** says what failed and why, in one sentence; the
  call continues.

## Core

- `ScreenSharing::Unavailable(Unshareable)`: why this machine can't
  share. Variants: `NoX11Session`, `NoXExtension { name }` (the server
  lacks one the capture needs), `NoGpuExport` (DRI3 with glamor off, or
  no render node for the server's GPU), `NoEncoder { device }` (no VA-API
  H.264 encoder with video processing on the server's GPU),
  `XServer { failure }` (a request the check makes failed, or a screen
  that isn't 24 bits deep, in X's terms), `SignedOut`.
  The desktop says each as the tooltip.
- Pause: `pause_share` and `resume_share`; `ShareState::On` says whether
  it is paused; the port's `set_share_paused` mutes and unmutes the
  share's tracks. A share whose track is muted is
  `PictureKind::Screen { paused: true }`; a muted camera is turned off,
  and no picture.
- Share options kept in call settings with resolution and frame rate:
  show cursor (`ShareQuality::cursor`, a `ShareCursor`), share sound
  (`ShareQuality::sound`, a `ShareSound`, sent by default).
- `ShareState::On { showing: ShareShowing, paused }`: what a share
  shows, a screen or a window (its title, whether it is on screen), and
  whether "source" fits the encoder. The media engine reports it as
  `MediaEvent::ShareShowing` whenever it changes; macOS reports none, so
  its share is a screen that fits.
- A monitor unplugged during a share is a capture failure that names the
  output.

## Sound

The share sends the playback of the apps it shows, never Loaf's own, so
the call doesn't come back to everyone.

- Loaf captures from its own PipeWire input node, `loaf-share-sound`,
  linked to no device, in stereo at 48 kHz, sent as 10 ms frames on the
  share's sound track.
- Loaf links apps' playback streams (`Stream/Output/Audio`) to it,
  channel by channel; a mono or centre channel feeds both sides. A
  monitor share takes every app's; a window share takes only the
  streams of the process its `_NET_WM_PID` names, or every app's when
  the window names none. A stream's process is the
  `application.process.id` of the PipeWire client that made it; a
  stream waits until that client's info has come, so Loaf's own is
  never linked, even for a moment.
- The node can be repatched in a graph tool. Loaf leaves links it
  didn't make alone, and doesn't make again a link of its own that was
  cut, until the share takes another app's sound or starts again.
- "share sound" off, or the share paused, stops the capture and mutes
  the sound track; turned on or resumed, the capture starts over, and
  links cut by hand are made again.
- A capture PipeWire won't start, or loses, is logged, and the picture
  goes on without sound.
- An app whose sound comes from another process (a browser's audio
  process, Wine) sends nothing in a window share.

## Tests

- **`loaf-codecs`, real GPU (`test:vaapi`):** an RGB DMA-BUF made with
  VA-API is encoded through `submit_dmabuf` and decoded back to the same
  picture, at the content's size and scaled.
- **Capture, real X server, ignored by default:** a monitor's and a
  window's picture reach the encoder; damage makes frames and no damage
  makes none past the repeat; the cursor shows only when asked.
- **Share sound, real PipeWire, ignored by default:** a tone played as
  the shared process reaches the share; one played as Loaf doesn't.
  Which links the node wants is unit tested on its own.
- **Core, on `MatrixMockServer` with `FakeMediaEngine`:** pause and resume
  reach the engine and show in `ShareState`; a muted remote share is
  paused; each `Unshareable` reaches the API; options are kept.
- **Desktop, `TestAppContext`:** the picker's tiles, pick, keys and states;
  the panel's rows, notes and disabled "source"; paused badges; each
  tooltip and banner.
- **By running the app:** a real call with a second client: a monitor, a
  window and the focused window shared; pause; a window moved to another
  workspace; unplugging a monitor; CPU use while sharing; the shared
  apps' sound heard on the other side, without the call's echo.

## Order of the work

1. `loaf-codecs` encodes a GPU RGB picture through VA-API.
2. A monitor shared: the X11 capture of a monitor, the share sent
   pre-encoded with the sharer's own picture, availability with its
   reasons, and the picker with its screens. One commit, as none of these
   is reached without the others.
3. Window capture, the window off screen, the window closed; the picker's
   windows.
4. The focused window.
5. Show cursor.
6. Pause, in core and both adapters.
7. Share sound.

Each commit is planned on its own.

## Calls made while writing this

Marked so Chris can overrule them:

- The capture has its own X connection.
- A window's new size is taken once it has held 300 ms.
- A window is copied on the GPU into the capture's own pixmap, not read
  from its own pixmap (`NameWindowPixmap`): the cursor can't be drawn into
  an app's buffer, a 32-bit window needs converting, and the capture's
  pixmap is exported once per size rather than each time the app's
  pixmap changes. The copy takes about 0.1 ms.
- The repeat while nothing changes is once a second.
- The picker's pictures are refreshed about once a second.
- A share on "source" whose window grows past 4096 pixels moves to 1440p.
- With "source" too large, the panel shows 1440p chosen and "source"
  unavailable; the setting stays "source", so a later share that fits is
  sent at its own size.
- A monitor unplugged during a share is a failure with a banner.
- A share of the focused window starts at the next window focused, as
  Loaf has the focus while the person picks.
- A quality chosen during a share reopens the encoder only; what is
  shared stays, a window held after it was closed too.
- On the receive side, VA-API's decoded picture is drawn with no fence;
  whether `kodecs` waits for the decode before exporting is checked, and
  fixed if not.
