# The camera on hardware codecs, and Loaf's own video codec crate

Date: 2026-12-27
Status: approved by Chris 2026-12-27
Plan: [hardware video codecs](../plans/2026-12-27-hardware-video-codecs.md)
Stacked on: `claude/screenshare-macos-1dcc69` (PR 52)
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10638035919
Builds on: [video in a call](2026-12-24-voice-video-design.md),
[sharing your screen on macOS](2026-12-25-screen-share-macos-design.md)
Corrects: the "VP8" call in the video doc, which Chris never made.

## Why

Chris, 2026-12-26: "I want the camera on H.264 on macos. I want NVENC and
VA-API decode and encode for the webcam. Only then will we continue with
screenshare on linux."

Today the camera is sent as VP8 encoded in software with three simulcast
layers, and every received video on Linux is decoded in software. Hardware
encode and decode are the standard for Loaf's video on every platform.

## Goals

- The camera is sent as H.264, one layer, encoded in hardware: VideoToolbox
  on macOS, VA-API or NVENC on Linux.
- Received video is decoded in hardware where the machine has a decoder for
  its codec: VideoToolbox on macOS, VA-API or NVIDIA's decoder on Linux.
- A machine with no hardware for a codec still sends and receives: Loaf
  owns the software fallbacks too.
- One crate, `loaf-codecs`, holds every encoder and decoder. It knows
  nothing of LiveKit, GPUI or Matrix, so any Loaf client can use it.
- Everything works inside the Flatpak sandbox.
- No per-frame copy or conversion that isn't needed. The ones that stay are
  under "Copies per frame".

## Non-goals

- Simulcast (Chris, 2026-12-26: "No simulcast in any scenario right now.").
- H.265, sent or received (Chris, 2026-12-27: "But loaf just doesn't
  support H.265?"). Loaf doesn't offer it, so the call server never sends
  it to Loaf.
- Moving the screen share's encoder. See "The screen share".
- Reading the camera's MJPEG mode on Linux. See "Follow-ups".
- The camera portal on Linux and screen sharing on Linux: their own
  sessions, which continue on top of this branch.
- Any new screen, control or wire.

## Anti-goals

- A dependency's software default shipped as if it were a decision.
- A codec chosen because another client uses it.
- A codec that runs in software on a machine whose hardware can do it.
  Chris, 2026-12-27: "the default across the board should be hardware
  encode/decode for the codecs we support with fallback to software on
  platforms that can't do hardware encode or decode. And remember some
  platforms have decode for AV1 without encode for example." Encode and
  decode are looked up separately, per codec, per machine. libwebrtc's own
  codecs are fine wherever they meet this (same message: "I'm cool using
  webrtc's implementation IF it gets me what I want").
- New C or C++ of ours beyond the changes Chris approved in the fork: the
  deleted H.265 line, the decoder backend as a parameter of the
  factory's constructor (both 2026-12-27), and the binding of libyuv's
  `YUY2ToNV12` as `yuv_helper::yuy2_to_nv12` (2026-12-27, chosen over a
  loop of ours in Rust and over the `yuv` crate, which has no YUYV to
  NV12 conversion). The lines he allowed for a frame's rotation were not
  needed.
- `unsafe` in Loaf's crates outside the two places Chris allowed:
  the macOS backend of `loaf-codecs` (2026-12-27) and the buffer import in
  `vendor/gpui-pre-wgpu` (2026-12-27).
- A timer, retry or queue of ours over what LiveKit runs.
- A LiveKit, GPUI, kodecs or VideoToolbox type in core's public API.
- Tokens, TURN credentials or media keys in a log: LiveKit's log filter
  stays as it is.

## Approaches

How Loaf gets hardware codecs:

1. **Patch libwebrtc's codec factories in the fork.** The fork already has
   C++ VA-API and NVIDIA encoders and an NVIDIA decoder, compiled only when
   headers are found at build time. It has no VA-API decoder, takes I420
   from memory, has no software fallback when a hardware encoder fails to
   start, and every addition is C++. Rejected: new C++, and half the path
   stays the dependency's.
2. **Decode in Rust, keep libwebrtc's encoders.** Smaller. Rejected by
   Chris, 2026-12-26: "Wrong takeaway. That means we own software decode
   fallbacks when a mchine doesn't support hardware encode. You're still
   giving me lazy solutions."
3. **Loaf owns encode and decode in one Rust crate (picked by Chris,
   2026-12-26: "Can we turn this into a unified encode/decode crate that we
   then use in our loaf clients?").** LiveKit carries encoded frames both
   ways and never touches a pixel of the camera or of received video.

Which crates do the work (each put to Chris by name):

| Job | Crate | Ruling |
|---|---|---|
| VA-API encode and decode | `kodecs-vaapi` 0.8 | Chris, 2026-12-26: "kodecs-vaapi" |
| NVENC and NVIDIA decode | `kodecs-nvenc` (0.6.1 was read; 0.7.1 came out 2026-12-27 and is read before it is pinned) | Chris, 2026-12-26: "I'm not too concerned." |
| H.264 in software, both ways | `kodecs-h264` 0.6 (pure Rust) | same |
| VideoToolbox | `videotoolbox` 0.23 with `apple-cf` 0.12 | `unsafe` allowed 2026-12-27 |
| VP8, VP9 and AV1 decode on VA-API | `cros-codecs` 0.0.6 (ChromeOS's decoders) | Chris, 2026-12-27: "Use cros-codecs" |
| VP8 and VP9 decode on NVIDIA | `kodecs-nvenc`, with the two codecs added in Loaf's copy and offered upstream | this doc's call, on the pattern of the profile option |
| AV1 and VP9 decode on macOS | the same `videotoolbox` crate, through its raw calls | this doc's call, inside the `unsafe` Chris allowed |
| VP8 and VP9 decode in software | `vpx-rs` 0.2 on the system's libvpx | Chris, 2026-12-27: "Yes, add them" |
| AV1 decode in software | `dav1d` 0.12 on the system's libdav1d; of a frame that holds several pictures (spatial layers) the last, highest one is drawn | same |

kodecs is a month old and changes fast (0.x, breaking minor versions), so
each kodecs crate is pinned to an exact version.

## How video moves

LiveKit's fork already sends frames an app encoded itself, and an open
upstream pull request (livekit/rust-sdks 1515, not merged) adds the receive
side. Loaf uses both.

### Sending the camera

- The camera's track is made with `NativeVideoSource::new_encoded` and
  published with `video_codec: H264`, `video_encoder: PreEncoded`,
  `simulcast: false`.
- Each captured frame goes to a `loaf_codecs::Encoder`; the access unit it
  returns goes to `capture_encoded_frame`. LiveKit copies the payload once
  and encrypts it in encrypted calls, as it does any frame.
- Before each picture is encoded the adapter reads `take_keyframe_request`
  and `take_rate_control_request`. A keyframe request makes that frame a
  keyframe, and so does having sent no frame yet: an encoder that drops
  its first pictures is asked for a keyframe until one frame has gone
  out. A new bitrate target is given to the encoder with
  `set_bitrate`. A new frame-rate target is not applied: no backend changes
  frame rate without being reopened, and the camera runs at one rate.
- LiveKit only moves these requests forward while frames arrive, so they
  are read once per frame and nothing polls on a timer.
- The stream is 30 frames a second at the size of the camera's pictures:
  1280 by 720 is asked of the camera, and a camera that gives another
  size is encoded and sent at that size. Starting bitrate: 1.7 Mbit/s, LiveKit's own figure for this size
  (this doc's pick, a tuning number; LiveKit's targets replace it as soon
  as the call reports them).
- Every backend encodes Constrained Baseline with no frame reordering,
  which is what LiveKit labels a pre-encoded H.264 stream
  (`profile-level-id=42e01f`). `kodecs-vaapi` only encodes Main profile
  today, so it gets a profile option, written in Rust, offered upstream,
  and used from a Loaf copy until upstream merges it (Chris, 2026-12-27:
  "Yes, patch kodecs").

### Receiving video

- The fork carries pull request 1515, taken at its head on the day it is
  merged into the fork's branch. It conflicts with the fork in the
  factory's files (`libwebrtc/src/native/peer_connection_factory.rs`,
  `webrtc-sys/src/peer_connection_factory.cpp`,
  `webrtc-sys/include/livekit/peer_connection_factory.h`); resolving them
  and committing to the fork are tasks of this plan. Pushing the fork and
  moving Loaf's pin to it are asked of Chris when they come.
- `livekit` comes from crates.io and builds its own factory
  (`lk_runtime.rs`), so the app can't pick a decoder. The fork's
  `libwebrtc` crate makes the pass-through decoder what every factory it
  builds uses, in Rust, on every platform (this doc's call: the other way
  is patching a third crate). It is all or nothing: every received video track, cameras and
  screen shares alike, arrives as encoded access units after the jitter
  buffer and after decryption.
- The pass-through's list of codecs is H.264, VP8, VP9 and AV1. The H.265
  line is deleted from the C++ the pull request adds (Chris, 2026-12-27:
  "Yes, drop H.265").
- Loaf draws with the rotation the sender marked (a phone held upright).
  The pull request's head as merged (f9a4ee1d) already sets the rotation
  on the frame in its C++, so the fork adds only the Rust field,
  `ReceivedEncodedFrame::rotation`, and no C++ (Chris had allowed a few
  lines, 2026-12-27: "Yes, add them"; none were needed).
- LiveKit builds its factory with `with_options(zero_playout_delay, true)`,
  and the pull request's only constructor that takes a decoder backend
  takes neither option, so Rust alone can't make LiveKit's factory pass
  frames through. `create_peer_connection_factory_with_options` takes the
  backend as a third parameter: one line in the C++ header, two in the
  source (Chris, 2026-12-27: "Yes, add them"). The fork's `default` and
  `with_options` pass `PassThrough`; a factory that decodes is built with
  `with_video_decoder_backend(Auto)`.
- Each received track's `NativeEncodedVideoStream` feeds a
  `loaf_codecs::Decoder` for its codec. Decoded pictures go to the
  `VideoFeed` that the grid draws, as today.
- The stream lets up to 30 frames wait for a track's decoder
  (`max_pending_frames`, about a second; this doc's pick, a tuning
  number). Past that it lets them all go and asks for a keyframe, which is
  the stream's own behaviour.
- When a decoder reports it needs a keyframe (start, an error, a backend
  change), the adapter calls the stream's `request_keyframe`.
- A keyframe opens the decoder of its codec; a delta frame with no open
  decoder of its codec asks for a keyframe. A frame the stream marks as
  following a gap is not decoded: the stream has already asked for a
  keyframe, and what the frame builds on is missing.
- A track nothing draws is still switched off with `set_enabled(false)`,
  so nothing is decoded for it.

### The screen share

A screen share is sent the way the camera is, on every system: its
pictures go to `loaf_codecs::Encoder` on a thread of the share's, and
LiveKit sends the H.264 as it is (Chris, 2027-01-01: "I want a unified
encode and playback system... Loaf codec's job is to own the process").
There is one pipeline, `media_engine/share/picture.rs`; a system differs
only in how its capture hands over a picture (a pixel buffer on macOS, a
GPU buffer or NV12 in memory on Linux). libwebrtc encodes no video of
Loaf's. Receiving a screen share goes through `loaf-codecs` like any
video.

## The crate

`crates/loaf-codecs`, a workspace crate. Its dependencies are the codec
crates above and nothing of LiveKit, GPUI or Matrix.

### What it offers

- `Codec`: `H264`, `Vp8`, `Vp9`, `Av1`.
- `Encoder::open(EncoderConfig) -> Result<Encoder, EncoderError>`, with
  `EncoderConfig::new(size, colour, frame_rate, bitrate)`. H.264 only: it
  is the only codec Loaf sends.
  - `encode(&CapturedPicture, Keyframe) -> Result<EncodedFrame, EncoderError>`
  - `set_bitrate(Bitrate)`
  - `EncodedFrame`: Annex B bytes with 4-byte start codes, and whether it
    is a keyframe. Keyframes carry their parameter sets.
- `Decoder::open(Codec) -> Result<Decoder, DecoderError>`
  - `decode(&[u8], Timestamp) -> Result<Decoded, DecoderError>`, where
    `Decoded` is a picture, nothing yet, or "needs a keyframe".
- `CapturedPicture`: what a camera gives. On macOS a pixel buffer; on
  Linux NV12 in memory.
- `DecodedPicture`: what can be drawn.
  - a macOS pixel buffer
  - an NV12 picture in a GPU buffer (a DMA-BUF), from VA-API
  - NV12 planes in memory, from NVIDIA's decoder
  - I420 planes in memory, from the software decoders
- `Keyframe` is an enum (`Forced`, `AsNeeded`), not a bool.
- Names here are working names; the plan fixes them.

### Colour

Added 2026-12-30 with the Linux screen share. No part of the pipeline
picks a colour for a picture: what makes a picture says how its samples
stand for colours, and that travels with it to the stream and to the draw.

- `Colour { matrix, range }`, with `Matrix` one of `Bt601`, `Bt709`,
  `Bt2020`, `Smpte240m` and `Range` one of `Limited`, `Full`. Neither has
  a default.
- Every picture type has one and can't be built without it:
  `Nv12Picture::new(size, colour, ..)`, `I420Picture::new(size, colour, ..)`,
  `GpuPicture::of_yuv(.., colour)` (`of_rgb` for RGB, which has no matrix).
  A macOS `PixelBuffer` is built with `TryFrom<CVPixelBuffer>`, which reads
  the range from the pixel format and the matrix from the buffer's
  `CVImageBufferYCbCrMatrix` attachment, and fails with
  `PixelBufferError::{NotNv12, NoMatrix, MatrixNotDrawn}`.
- An encoder is opened for one colour and writes it into the stream (the
  H.264 VUI). A picture of another colour is refused with
  `EncoderError::OtherColour { opened, given }`; the desktop's encoder
  thread opens a new encoder when the size or the colour changes. A
  backend that can't write a matrix fails to open with
  `BackendError::MatrixNotWritten` and the next backend is tried.
- A decoder reads the colour its stream states (the H.264 SPS VUI, the VP9
  frame header, the AV1 sequence header; VP8 is BT.601 limited by RFC
  6386) and every decoded picture carries it. A stream that names a matrix
  Loaf doesn't draw is refused with `DecoderError::MatrixNotDrawn { codec,
  matrix }`.
- **The one rule.** A received stream may state no matrix or no range.
  What it leaves out is taken in one function,
  `Colour::of_an_unlabelled_stream`: BT.601 up to 576 rows and BT.709
  above, limited range. This is the convention H.273 names for unlabelled
  video, and it is the only place a colour is not read from its source.
- Pictures carry the matrix and the range, not primaries or transfer. The
  software encoder writes those two as unspecified; VA-API and NVENC write
  the matrix's own standard.
- The draw reads the picture's colour. GPUI's `YuvMatrix` has the same four
  variants and, like `YuvRange`, no default, and a macOS pixel buffer is
  drawn with the matrix its `SurfaceSource::Surface` carries.
- Captures: the Linux camera's colour is what V4L2 says of its format
  (`colorspace` and `quantization`, each by the kernel's default mapping
  where the driver leaves it at the default). The `v4l` crate doesn't
  expose `ycbcr_enc`, so a driver that sets a matrix other than its colour
  space's default isn't seen. The macOS camera and screen capture read the
  buffer's attachment; a camera whose buffers name no matrix is reported
  as `CameraError::WrongFormat`.

### Which backend runs

Chosen when the encoder or decoder is opened, hardware first:

| | macOS | Linux |
|---|---|---|
| H.264 encode | VideoToolbox, then `kodecs-h264` | VA-API, then NVENC, then `kodecs-h264` |
| H.264 decode | VideoToolbox, then `kodecs-h264` | VA-API, then NVIDIA, then `kodecs-h264` |
| AV1 decode | VideoToolbox (Apple silicon from the M3), then `dav1d` | VA-API, then NVIDIA, then `dav1d` |
| VP9 decode | VideoToolbox, then `vpx-rs` | VA-API, then NVIDIA, then `vpx-rs` |
| VP8 decode | `vpx-rs` (macOS has no hardware for it) | VA-API, then NVIDIA, then `vpx-rs` |

Encode and decode are looked up separately: a machine that decodes AV1 in
hardware and can't encode it is the ordinary case. Loaf sends H.264 only,
so H.264 is the one codec with an encoder.

- A backend that fails to open is skipped and the next is tried. The
  reason is logged once with the backend's name and its error.
- A backend that fails while running is closed, the next one is opened in
  its place, and the stream continues from a keyframe (forced when
  sending, requested when receiving).
- The backend in use is logged at open, so a report from the field says
  which path a machine took.
- VA-API decode comes from two crates: `kodecs-vaapi` for H.264 and
  `cros-codecs` for VP8, VP9 and AV1. Loaf asks the driver whether it
  decodes the codec before opening, so a GPU that lacks one (AMD has no
  VP8) refuses the open and the next backend is tried.
- `cros-codecs` writes into frames Loaf hands it. Loaf's frame type has
  VA-API allocate each surface and exports its buffer as the surface is
  made, so the renderer imports and draws it like `kodecs-vaapi`'s. (The
  design first said GBM; Mesa's GBM on AMD allocates no NV12.)
- Loaf builds `cros-codecs` and `cros-libva` from its own forks (Chris,
  2026-12-28: "Fork cros-codecs"), which carry the two fixes named under
  "Proved".
- What has been run, and what has not, is under "Proved" below.

### Proved

On the Mac (M2 Max, macOS 27), 2026-12-27 and 2026-12-28:

- VideoToolbox encodes and decodes H.264 in hardware; the encoder's
  stream is Constrained Baseline (profile 66).
- VideoToolbox decodes VP9 in hardware once the supplemental decoder is
  registered. It refuses AV1 on this chip (status -12906), so AV1 there is
  dav1d. AV1 through VideoToolbox has not run on any machine of ours.
- In a real call on livekit.loaf.moe, signed in as the test account: the
  camera went out as H.264 from VideoToolbox (the log's `video is encoded
  backend=VideoToolbox`) and another client showed it; that client's VP8
  camera was decoded by libvpx and drawn (`video is decoded codec=VP8
  backend=software`). H.264 received and decoded by VideoToolbox in a
  call has not been seen: it needs a second client that sends H.264.
- That call found a defect in the fork: a pass-through connection is made
  with pre-render smoothing off, LiveKit sets the connection's
  configuration again without naming a smoothing, and libwebrtc refuses
  the change, so every join failed. The fork's `set_configuration` now
  keeps the connection's own smoothing when the new configuration names
  none (Rust only; fork commit `b503e2da`).

On the AMD machine (Radeon RX 9070, RADV and radeonsi from Mesa 26.3.3,
libva 1.24), 2026-12-28:

- The double import works. `kodecs-vaapi` decodes an H.264 frame and
  exports one buffer holding both planes (one layer, NV12, AMD's tiled
  modifier). wgpu-hal imports that buffer twice, the luma plane as
  `R8Unorm` and the chroma plane as `Rg8Unorm`, each at its offset and
  pitch; the picture drawn from them is within 1 per channel of the same
  frame converted on the CPU.
- `cros-codecs` 0.0.6 does not decode on this machine as published. Three
  things stop it:
  1. `cros-libva` 0.0.12, which it pins exactly, does not compile against
     libva 1.23 or later (a VP9 encode struct gained two fields). Its
     repository has the fix (pull request 37); no release does.
  2. Its VA-API backend opens a placeholder context for H.264 Main at 16
     by 16 pixels and panics when the driver refuses; radeonsi refuses
     (VA error 19, resolution not supported). The size is hard-coded,
     in the release and in its repository.
  3. Its GBM helper asks for a ChromeOS buffer flag Mesa doesn't have,
     and Mesa's GBM on this GPU doesn't allocate NV12 with any flag.
- With 1 fixed, the placeholder opened at 256 by 256, and a frame type
  of Loaf's that has VA-API allocate each surface and exports it at once,
  `cros-codecs` decodes VP9 and AV1 here in `BlockingMode::Blocking`: 30
  frames in, 30 pictures out for each, none late, and the pictures are
  byte for byte what libvpx and dav1d decode from the same streams. The
  exported buffer has the layout `kodecs-vaapi` exports (one buffer, NV12,
  the same modifier), so the import proved above draws it.
- VP8 is refused by the driver, as expected on AMD, at the first frame
  rather than at open ("Could not create VAConfig!").
- `vpx-rs` 0.2.1 does not compile on this machine: `env-libvpx-sys`
  5.1.3 generates its bindings with bindgen 0.68.1, which with clang 23
  emits libvpx's structs without their fields. With bindgen 0.72.1 (one
  line of that crate's manifest) they are whole.
- `vpx-rs` 0.2.1 lends each decoded plane as width times height bytes,
  while libvpx places rows a stride apart. This machine's libvpx (1.17)
  pads the rows of a 128-wide VP9 frame to 192, so the last rows were
  out of reach and Loaf refused the picture. With the plane running to
  the last sample of its last row, the codec crate's 33 tests pass here.
- Loaf builds five crates from its own forks, each pinned by commit in
  `[patch.crates-io]` or as a git dependency: `env-libvpx-sys` (bindgen
  0.72), `vpx-rs` (the plane length), `cros-libva` (libva 1.23 and
  later), `cros-codecs` (the placeholder context takes the driver's
  smallest size) and `kodecs` (the H.264 profile).
- Loaf's `kodecs` branch adds `Config::h264_profile` to the VA-API
  encoder (Main stays its default). With Constrained Baseline the AMD
  driver opens its own profile for it, the stream's SPS says profile 66
  with `constraint_set1_flag`, its PPS says CAVLC, and `kodecs-h264`
  decodes ten frames of it within 35 dB of their source.
- The same branch adds VP8 and VP9 to the NVIDIA decoder. A VP9 picture
  shown again comes out at the showing frame's time, as AV1's does. Both
  pass on the crate's fake driver; neither has run on an NVIDIA card.
- Loaf's VA-API H.264 backend passes on the AMD GPU: its frames decode
  in software within 8 per luma sample, a forced keyframe is one, the
  decoder's pictures stay on the GPU and read back within 8 of their
  source, a stream that changes size is followed, and a picture is still
  readable after its decoder is dropped.
- VA-API encode copies each camera picture once, into the GPU's surface:
  the camera's conversion already packs the rows as `kodecs-vaapi` takes
  them. A picture that isn't packed (none is made today) is packed first.
  A camera that hands over GPU buffers would need no copy.
- `cros-codecs` asks for a new frame for every picture, so VP9 and AV1
  decode makes and exports one VA surface a picture. Nothing is copied;
  reusing surfaces is a later saving.
- Loaf's `cros-codecs` backend passes on the AMD GPU: VP9 and AV1 sample
  streams give one picture a frame with the luma libvpx and dav1d decode,
  a picture reads back after its decoder is dropped, and VP8 is refused
  at open and decoded by libvpx.
- Loaf's NVIDIA backend compiles and is linted, and on a machine with no
  NVIDIA driver its opens fail with the driver's load error, so the next
  backend is tried (run on the AMD machine). Its encoder writes NVENC's
  Baseline profile at a constant bitrate with a tenth of a second of
  buffer, and its decoder copies each picture off the card. None of it
  has run on an NVIDIA card.
- The tests that need a GPU are ignored in `mise run test` and run by
  `mise run test:vaapi` (written against AMD's driver, which has no VP8)
  and `mise run test:nvidia`.
- The wgpu renderer draws a picture VA-API decoded straight from its
  buffer on the AMD GPU: a 640 by 360 H.264 picture (368 rows in the
  buffer) imported and drawn has every pixel within 1 of the same
  picture downloaded and uploaded; the renderer lets go of a picture when
  its stream's next frame is drawn and when the stream is no longer
  painted. NV12 from memory draws within 1 of the same picture as I420
  on Metal and on wgpu.
- A picture from `cros-codecs` holds its own handle on the buffer, which
  no later picture is decoded into. Reading one back opens a VA-API
  display for the read, since the decoder's display stays on the
  decoder's thread.

### Errors

Typed, per CLAUDE.md. Working shape:

- `EncoderError::NoEncoder { tried: Vec<BackendFailure> }`: every backend,
  software included, failed to open.
- `EncoderError::Failed { backend, source }`: a running encoder failed and
  nothing took its place.
- `DecoderError` mirrors these, plus `Malformed { codec }` for bytes no
  decoder would take.
- `BackendFailure` names the backend and holds its error whole (code and
  text). Each backend's error converts through `From`.

### Threads

`kodecs` encoders and decoders can't move between threads. The crate's
types are plain blocking values; the desktop adapter gives each its own
thread: one for the camera's encoder, one per received track being drawn.

The camera's encoder is opened on its own thread, for the size of the
first picture the camera gives, and opened again for a picture of another
size; the new encoder starts with a keyframe and keeps the bitrate last
asked for. An encoder that doesn't open stops the camera the way one that
fails does. The capture hands each picture over without
waiting: one picture waits while another is encoded, and a picture taken
while one already waits is dropped, so a slow encoder lowers the frame
rate and never delays the camera or the self view. An encoder that fails
with no backend left reports once and its thread ends; the camera stops
with that cause.

### `unsafe`

The workspace forbids `unsafe`. `loaf-codecs` allows it in one module, its
macOS backend, for four things no safe crate offers:

- building the decoder's format description from the stream's parameter
  sets
- building the sample buffer the decoder takes
- turning the camera's pixel buffer, which the fork hands over as objc2's
  `CVPixelBuffer`, into the `apple-cf` type VideoToolbox takes, and the
  decoder's output back into the objc2 type GPUI draws
- opening AV1 and VP9 decoders: the format description with its `av1C` or
  `vpcC` atom, the hardware check, and registering macOS's supplemental
  decoder (about four raw calls)

Each sits behind a safe function with its safety argument written beside
it. Everything else in the crate stays under `forbid`.

`apple-cf` runs a Swift build, so building on macOS needs the Swift
toolchain that ships with Xcode.

## Drawing

### macOS

VideoToolbox decodes into a pixel buffer, which the Metal renderer draws
with no copy, with the matrix the stream states (it drew every pixel
buffer as BT.601 before 2026-12-30). Software-decoded I420 is uploaded as
today.

### Linux

The wgpu renderer in `vendor/gpui-pre-wgpu` draws I420 from memory today.
It gains two sources:

- **NV12 in a GPU buffer** (VA-API decode). The renderer imports the
  buffer and samples it: Y as a one-channel texture, UV as a two-channel
  texture. No copy. The import is wgpu-hal's
  `texture_from_dmabuf_fd` on Vulkan, which is `unsafe`; it lives in the
  vendored renderer (Chris, 2026-12-27: "Yes, in this PR"). The renderer
  holds the decoded picture until the next frame of its stream replaces
  it or the stream is no longer painted, so the decoder writes nothing
  into a buffer that can still be drawn. A buffer that fails to import
  draws nothing and is logged once, and the renderer tells the picture
  (`GpuNv12::mark_not_imported`): the feed's pictures are read back into
  memory from the next one on, for as long as the feed lasts. wgpu-hal 30.0.2 documents
  the call as taking single-plane buffers only, and VA-API exports NV12 as
  one buffer holding both planes, so the same buffer is imported twice at
  the two planes' offsets. The device must be created with
  `Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF`.
- **NV12 in memory** (the own camera's preview, NVIDIA decode). Two plane
  uploads, as I420 has three. The Metal renderer draws this layout too,
  so the fork's render tests cover it on both renderers on the Mac.

GPUI's frame type holds one of the three layouts (`VideoPixels`: I420,
NV12, and on Linux NV12 in a GPU buffer), made by `VideoStream::frame`,
`nv12_frame` and `gpu_nv12_frame`. One shader draws all three: an NV12
frame binds its two-channel chroma texture where I420 binds U and V, and a
flag in the surface's parameters says which channel holds V.
`GpuSpecs::imports_gpu_buffers` says whether a window's renderer draws a
GPU buffer.

No Rust project was found shipping this import for NV12, so it is the
least proven piece. The plan's first task proves exactly that double
import on the AMD machine
before anything is built on it. If it can't be made to work there, that
goes back to Chris; it is not swapped for the copy.

A machine where the import isn't available at run time (the renderer is
not on Vulkan, or the driver lacks the DMA-BUF import feature) is found
when a picture's video is first drawn: the `Video` element notes on its
feed what its window's renderer says (`GpuSpecs::imports_gpu_buffers`),
and the picture's decoder thread asks the feed before each frame. There,
and until the feed is first drawn, VA-API pictures are read back into
memory and uploaded. Each picture's decoder logs that once.

## Copies per frame

A copy is a pass over the picture's bytes; a conversion changes its
format.

| Path | Copies and conversions of ours |
|---|---|
| Own camera to the encoder, macOS | none: VideoToolbox reads the camera's pixel buffer |
| Own camera to the software encoder, macOS | one copy of the pixel buffer's planes into memory, one pass splitting the chroma pairs into the two planes OpenH264 takes |
| Own camera to the screen, macOS | none: the same pixel buffer is drawn |
| Own camera to the encoder, Linux, VA-API | one conversion (YUYV to NV12 by libyuv's `YUY2ToNV12`, with its rows packed as the encoder takes them; 0.054 ms a frame at 720p, measured there 2026-12-27), one copy into the encoder's GPU surface |
| Own camera to the encoder, Linux, NVENC | the same conversion, one upload to the GPU |
| Own camera to the software encoder, Linux | the same conversion, one pass splitting the chroma pairs into the two planes OpenH264 takes |
| Own camera to the screen, Linux | one upload of the same NV12 picture |
| Encoded frame to LiveKit, both | one copy of the access unit, inside LiveKit |
| Received video decoded by VideoToolbox | none: the decoder's pixel buffer is drawn |
| Received video decoded by VA-API | none: the decoder's GPU buffer is imported and drawn |
| Received video, Linux, NVIDIA | one download, one upload: `kodecs-nvenc` can't hand out a buffer the renderer can import |
| Received video decoded by VA-API, where the buffer isn't imported | one download, one upload |
| Received video decoded in software, AV1 | one upload of dav1d's own planes; the shader converts |
| Received video decoded in software, H.264, VP8, VP9 | one copy of the decoder's planes, row by row without the padding the decoder keeps beside them, then one upload; the shader converts |

Measured 2026-12-26 on the AMD machine (Radeon RX 9070, Mesa 26.3.3): the
camera's own buffer can't be given to VA-API. Mesa refuses it at 1280 by
720 (`import a 1280x720 DMA-BUF as a surface: VaError(2)`). Having the
camera write into GPU buffers worked for 100 frames and then hit a kernel
bug when the camera closed (`kernel BUG at drivers/dma-buf/dma-buf.c:1730`),
so it is not used. The conversion in memory stays.

## What the user sees

Nothing new is drawn and no wire changes.

- Every codec Loaf offers has a decoder on every machine, so no tile can
  fail for want of a decoder.
- The camera keeps its states and messages. One cause is new: every
  encoder, software included, failed. It is reported through the camera's
  existing "not sent" path. Its line, in `messages.rs`: "The camera's
  video can't be encoded: {error}." with the last encoder's error whole
  (Chris, 2026-12-27: "Yes, that line").

## Flatpak

Flatpak is the primary Linux distribution.

- This repository has no Flatpak manifest yet. What follows is what the
  manifest must carry when it is written; this PR adds no manifest
  (Chris, 2026-12-27).
- `--device=dri` gives the sandbox the GPU's render nodes (VA-API) and
  NVIDIA's device nodes.
- VA-API: the freedesktop 25.08 runtime ships libva; AMD's H.264 comes
  from the Mesa "extra" extension, Intel's from `VAAPI.Intel`. Both
  install automatically.
- NVIDIA: `libnvidia-encode`, `libnvcuvid` and `libcuda` come from the
  `GL.nvidia` extension matching the host's driver, installed
  automatically.
- libvpx and libdav1d are in the runtime.
- The kodecs crates load their libraries at run time, so a machine
  without them falls to the next backend.

## Build and CI

- `mise run linux-deps` adds `libvpx-dev`, `libdav1d-dev` (Chris,
  2026-12-27), `libva-dev`, which `cros-codecs` builds against, and
  `libgbm-dev`, which it links. `libclang-dev` is already there. The workflow doesn't
  change.
- macOS gets libvpx and dav1d from Homebrew through a mise task.
- The kodecs crates need no headers or toolkits at build time.
- `cros-codecs` links libva, so the Linux build doesn't start on a
  machine without libva installed. The Flatpak runtime always has it.
- This repository has no release workflow yet (only `ci.yml`), so nothing
  bundles libraries today. Whoever writes the macOS release has to carry
  libvpx and libdav1d into the app; that is noted on the card.
- Asked of Chris before each happens: any `Cargo.toml` commit that moves
  the fork's pin or adds a dependency CI builds, creating the Loaf copy of
  kodecs, the upstream pull request to kodecs, and every push.

## Tests

- In CI (no GPU): software H.264 encode then decode gives back the
  picture; VP8, VP9 and AV1 sample streams decode; AVCC to Annex B
  conversion; a hardware backend that fails to open or fails while running
  hands over to the next and asks for a keyframe (backends are injected);
  malformed input is `Malformed`, never a panic.
- Hardware tests are marked ignored and run by a mise task: VA-API ones
  over SSH on the AMD machine, VideoToolbox ones on the Mac.
- The adapter: keyframe and bitrate requests reach the encoder; a decoder
  asking for a keyframe reaches the stream; a track nothing draws decodes
  nothing.
- No test checks a label, a bitrate or a codec name against its own
  literal.

### In Chris's hands, once, at the end (AMD machine)

The pass runs the plain build (Chris, 2026-12-27: "Yes, plain build"), so
the sandbox itself is not checked here: that the render node and the
driver extensions are reachable from inside it is checked when the
manifest is written.

1. Join a call with the camera on; another client
   sees it. The log names VA-API as the encoder.
2. See a Mac's camera in the same call. The log names VA-API as the
   decoder and the buffer import as the drawing path.
3. An encrypted call, both directions.
4. A call on a poor connection: the picture's quality follows the bitrate
   and recovers.
5. A screen share from a Mac is seen.
6. A VP9 or AV1 camera from another client is seen; the log names VA-API
   as its decoder.

NVENC and NVIDIA decode ship without having run on our hardware. Their
code paths are covered by the injected-backend tests only, and the log
line naming the backend is what a field report will carry.

## Specs corrected in the same change

- `2026-12-24-voice-video-design.md`: the "Published with the SDK's
  defaults: VP8 … this doc's call" lines and the copies table, replaced by
  a pointer here.
- `2026-12-25-screen-share-macos-design.md`: received shares are decoded
  by `loaf-codecs`.
- `2026-11-21-rust-rewrite-architecture-design.md`: hardware decode and
  buffer import are no longer a later optimisation.
- The "Not now" card for hardware decode
  (https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10636754152)
  is covered by this work except NVIDIA's download and upload.

## Follow-ups (not this PR)

- **The Linux camera reads YUYV only.** A Logitech C920 gives 10 frames a
  second at 720p in YUYV and 30 in MJPEG (measured). Until the camera
  reads MJPEG, that camera sends 10 frames a second however it is encoded.
  This belongs with the Linux camera session.
- NVIDIA decode without the download and upload: needs `kodecs-nvenc` to
  export a buffer.

## Left to the builder

- Final names and module layout inside `loaf-codecs`.
- How each thread hands frames across (the channel type).
- The exact property set for a low-latency VideoToolbox session.
- Sample streams for the decode tests.
