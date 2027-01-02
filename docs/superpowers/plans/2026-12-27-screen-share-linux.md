# Screen Share on Linux Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person in a call on Linux under Wayland shares a screen or a window with its sound, changes what is shared and its quality, and stops, with the core interface and UI the macOS share has.

**Architecture:** The desktop's ScreenCast portal (`ashpd`) picks the content and hands over a PipeWire connection; a PipeWire stream (`kodecs-pipewire`) delivers its frames as GPU buffers or mapped memory. Each frame is converted to NV12 at the chosen resolution (on the GPU through `loaf-codecs` where VA-API converts, in memory with libyuv otherwise) and sent pre-encoded through `loaf_codecs::Encoder`, as the camera is. The share's sound is a PipeWire capture stream of ours with every other app's playback linked into it. The fork gains a pre-encoded screen-share source that reports wanted keyframes, so a still screen answers them.

**Tech Stack:** Rust; `ashpd` 0.13 (`screencast`), `kodecs-pipewire` 0.3.1, `kodecs-vaapi` (`dmabuf`, `vpp`), `loaf-codecs`; the `Loaf-moe/rust-sdks` fork (Rust, and C++ in `webrtc-sys` for the keyframe report only).

**Spec:** `docs/superpowers/specs/2026-12-27-screen-share-linux-design.md`

## Global Constraints

- Hardware first: VA-API, then NVENC, then software H.264. Software encodes only where no hardware encoder opens, or the picture is larger than it takes.
- The share is sent as H.264, one layer, `simulcast: false`, `video_encoder: PreEncoded`, as the camera.
- C++ is written only in the fork, only for the keyframe report (spec, "A screen that isn't changing"). No C. No `unsafe` of ours.
- No timer, retry or queue of ours over what the portal, PipeWire or LiveKit runs.
- No portal, PipeWire, LiveKit, GPUI or kodecs type in `loaf-core`'s public API. `loaf-codecs` depends on none of LiveKit, GPUI, the portal or PipeWire.
- The person ending a share, by any route, shows no message.
- Features draw with `ui/` components only; nothing new is drawn. User text lives in `crates/loaf-desktop/src/messages.rs`, with the six sentences exactly as the spec's table has them.
- Errors are typed enums with the dependency's error kept whole; conversions are `From` impls; functions are named for what they do; no bool where an enum says more.
- No test checks a label or a sentence against its own literal.
- `kodecs-pipewire` is pinned with `=` at the kodecs fork's commit `d4d250de367606152f8ce0b7ee942583eea0883d`.
- Commands: `mise exec -- cargo nextest run -p <crate>`, `mise run lint`, `mise run test`. Nothing for Linux compiles on the Mac: Linux builds and tests go over `ssh -o BatchMode=yes faore@chris-pc sh -s < script` (its login shell is Nushell), in one build tree there, removed at the end.
- **Asked of Chris before it happens, every time:** any push (the fork's included); the `Cargo.toml` commit that moves the rust-sdks pin; any change to the kodecs fork. A proof in Task 2 that fails goes to Chris before anything is built on it.
- Commit messages say what the change does and end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. The shared window is resized or the monitor's mode changes mid-share: the stream renegotiates, the encoder reopens at the new size, and the others see the new picture starting with a keyframe.
2. Someone joins while the shared screen is still: they get a picture within a second, from the kept picture encoded as a keyframe.
3. A GPU buffer the driver refuses to import (a modifier VA-API doesn't take): the share goes on from buffers in memory, with one log line.
4. The picker is closed during "share something else": the running share is untouched, and no message shows.
5. An app starts playing sound mid-share, and Loaf's own call sound plays throughout: the new app is heard in the share and Loaf's is not.

Each has its test in the task that owns the code (Tasks 4 and 6, 1 and 6, 4, 5, 7).

## Files

| File | Holds |
|---|---|
| fork `webrtc-sys/src/passthrough_video_encoder.cpp`, `video_track.{cpp,rs}`, `include/livekit/video_track.h`; `libwebrtc/src/{native/,}video_source.rs` | the pre-encoded screen-share source and its keyframe report |
| `crates/loaf-codecs/src/linux/gpu_picture.rs` | `GpuPicture`, a captured GPU buffer of any layout |
| `crates/loaf-codecs/src/linux/gpu_converter.rs` (new) | `GpuConverter` |
| `crates/loaf-codecs/src/picture.rs`, `linux/vaapi_h264.rs` | `CapturedPicture::GpuNv12`, encoded as a GPU buffer |
| `crates/loaf-core/src/calls/share.rs` | the new `ShareError` variants |
| `crates/loaf-desktop/src/platform/pipewire_video.rs` (new, Linux) | a PipeWire node's frames; knows nothing of screens |
| `crates/loaf-desktop/src/platform/screen_capture/linux.rs`, `linux/portal.rs`, `linux/picture.rs`, `linux/sound.rs` (new) | the capture behind the seam |
| `crates/loaf-desktop/src/platform/media_engine/picture_encoder.rs` (renamed from `camera_encoder.rs`) | the encoder thread, for the camera and the share |
| `crates/loaf-desktop/src/platform/media_engine/share.rs`, `share/{macos,linux}.rs` | the share's picture, by platform |
| `crates/loaf-desktop/src/messages.rs` | the sentences |

---

### Task 1: The fork reports a wanted keyframe on a still screen share

Work in a worktree of `~/code/rust-sdks` on a branch `loaf/keyframe-report` cut from `5cf22d1e` (`loaf/encoded-receive`). The spike at `/private/tmp/claude-501/s/902296869845/scratchpad/rust-sdks-keyframe` shows the mechanism; write it again properly.

**Files:**
- Modify: `webrtc-sys/src/passthrough_video_encoder.cpp`, `webrtc-sys/src/video_track.cpp`, `webrtc-sys/include/livekit/video_track.h`, `webrtc-sys/src/video_track.rs`, `libwebrtc/src/native/video_source.rs`, `libwebrtc/src/video_source.rs`
- Test: `libwebrtc/src/native/encoded_video_stream.rs` (`loopback_tests`)

**Interfaces:**
- Produces: `NativeVideoSource::new_encoded_screen(resolution: VideoResolution) -> NativeVideoSource`; `NativeVideoSource::on_keyframe_request(&self, report: impl Fn() + Send + Sync + 'static)`, called from libwebrtc's encoder thread each time the pass-through encoder raises the request flag. `take_keyframe_request` is unchanged.

- [ ] **Step 1: Write the failing tests** in `loopback_tests`, with a `Loopback` whose source is made by `new_encoded_screen` (a field on `LoopbackConfig`):
  - `a_keyframe_asked_for_while_nothing_is_captured_is_reported`: after `start`, capture nothing, `remote_track.request_keyframe()`, and the `on_keyframe_request` closure runs within 3 s and `take_keyframe_request()` is then true.
  - `a_frame_handed_over_again_is_not_sent`: after `start`, capture nothing for 2.5 s; no frame arrives at the receiver, and the deltas sent afterwards are received contiguous with no keyframe request raised.
  - `a_camera_source_is_not_a_screen_share`: with `new_encoded`, capture nothing and ask for a keyframe; no report within 1.5 s (the camera keeps its timing).
- [ ] **Step 2: Run** `cargo test -p libwebrtc --lib -- loopback_tests --test-threads=1`. Expected: the three fail to compile.
- [ ] **Step 3: Implement.**
  - `InternalSource` takes whether it repeats its last frame; when it does, it is a screencast and calls `ProcessConstraints` with `min_fps = 0`, `max_fps = 60`.
  - `PassthroughVideoEncoder::Encode`: a buffer with the previous buffer's stream id and sequence number is a repeat: `OnFrameDropped`, chain untouched, and the request raised when `frame_types` asks for a key.
  - The source holds the report callback beside `keyframe_request_flag_`; `EncodedVideoFrameBuffer::request_keyframe` calls it after storing the flag. The bridge passes a `rust::Box` of a wrapper, as `NativeVideoSink`'s observer does.
- [ ] **Step 4: Run** the same command. Expected: all `loopback_tests` pass (22).
- [ ] **Step 5: Commit** in the fork. Ask Chris before pushing the branch; after his yes, push, and move the pin in `Cargo.toml` (ask again, with the commit named).

### Task 2: Proof on the AMD machine

A throwaway binary, not kept. Needs Chris at chris-pc's screen once, to click the picker.

- [ ] **Step 1:** In a scratch crate on chris-pc: `ashpd` ScreenCast session (monitor), `kodecs-pipewire` input stream on the node asking for DMA-BUF with the modifiers VA-API lists, each buffer made a `kodecs_vaapi::dmabuf::DmaBuf`, `vpp::Processor::resize` to 1920 by 1080 NV12, `encode::Encoder::submit_dmabuf`, 60 frames written to a `.h264` file.
- [ ] **Step 2:** Record, in the spec under "Proved": that import and conversion work with the compositor's modifier; `ffprobe` of the file; the largest H.264 size VA-API reports (`vainfo` and `encode::Limits`); the time `kodecs-h264` takes per frame at the first size above that limit.
- [ ] **Step 3:** With a second PipeWire connection to the session socket and sound playing from two apps and from Loaf: record how Loaf's own playback nodes are told apart in the registry (`application.process.id` against our own pid is the expected answer), and that a link made with `create_object("link-factory", …)` from a playback node's output ports to an unconnected capture stream of ours carries its sound.
- [ ] **Step 4:** Record what the stream and the portal session report when a shared window is closed and when the share is stopped from the desktop's indicator.
- [ ] **Step 5:** Anything that differs from the spec: correct the spec, tell Chris, and wait. Otherwise commit the spec's "Proved" section.

### Task 3: `loaf-codecs` converts and encodes a captured GPU buffer

**Files:**
- Modify: `crates/loaf-codecs/src/linux/gpu_picture.rs`, `src/picture.rs`, `src/linux/vaapi_h264.rs`, `src/lib.rs`, `src/error.rs`
- Create: `crates/loaf-codecs/src/linux/gpu_converter.rs`

**Interfaces:**
- Produces (Linux only):
  - `GpuPicture::new(fd: OwnedFd, format: DrmFormat, modifier: u64, size: Size, planes: &[GpuPlane]) -> Option<Self>` (`None` for no planes or more than four); `DrmFormat(pub u32)`.
  - `GpuConverter::open() -> Result<Self, BackendError>`; `GpuConverter::convert(&self, picture: GpuPicture, size: Size) -> Result<GpuNv12Picture, BackendError>`. `size` has even sides. Not `Send`: it lives on the thread that opened it.
  - `CapturedPicture::GpuNv12(GpuNv12Picture)`. `size()` gives its size; `in_memory()` gives `download()`'s picture.
- Consumes: `kodecs_vaapi::vpp::Processor::{open, import, resize}`, `dmabuf::DmaBuf`, `encode::Encoder::submit_dmabuf`, `GpuNv12Picture::from_exported`.

- [ ] **Step 1: Write the failing tests.** Plain (run in CI): `a_gpu_picture_takes_one_to_four_planes`. Ignored, named under `linux::vaapi` so `mise run test:vaapi` runs them:
  - `linux::vaapi::a_bgrx_buffer_is_converted_and_scaled_to_nv12`: a 1920 by 1080 XRGB8888 surface allocated through VA-API and filled with four colour quadrants, exported, wrapped as `GpuPicture`, converted to 1280 by 720; `download()` gives each quadrant's luma within 3 of BT.709's value.
  - `linux::vaapi::a_gpu_nv12_picture_is_encoded_without_a_download`: the converted picture as `CapturedPicture::GpuNv12` through `VaApiH264Encoder`; the frame decodes (`VaApiH264Decoder`) to the same quadrants.
  - `linux::vaapi::a_buffer_the_driver_refuses_is_an_error`: a `GpuPicture` with modifier `u64::MAX - 1`; `convert` is `Err`, and a second `convert` of a good buffer succeeds.
- [ ] **Step 2: Run** on chris-pc: `mise run test:vaapi`. Expected: compile errors.
- [ ] **Step 3: Implement.** `VaApiH264Encoder::encode` matches the picture: `GpuNv12` goes to `submit_dmabuf` (a `DmaBuf` built from the picture's fd, modifier and planes, colour BT.709), anything else to `submit_nv12` as today; `Error::Refused` from `submit_dmabuf` falls back to `in_memory()` and `submit_nv12` for that frame.
- [ ] **Step 4: Run** `mise run test:vaapi` on chris-pc and `mise exec -- cargo nextest run -p loaf-codecs` on both machines. Expected: pass.
- [ ] **Step 5: Commit.**

### Task 4: A PipeWire node's frames

**Files:**
- Create: `crates/loaf-desktop/src/platform/pipewire_video.rs`
- Modify: `crates/loaf-desktop/src/platform.rs` (the module, Linux only), `crates/loaf-desktop/Cargo.toml` (`kodecs-pipewire`, Linux target), root `Cargo.toml` (the pin)

**Interfaces:**
- Produces:
  ```rust
  pub(crate) enum Buffers { Gpu { modifiers: Vec<u64> }, Memory }
  pub(crate) enum RgbLayout { Bgrx, Bgra, Rgbx, Rgba }
  pub(crate) enum NodeFrame {
      Gpu(loaf_codecs::GpuPicture),
      Memory { layout: RgbLayout, size: Size, stride: u32, pixels: kodecs_pipewire::buffer::Lease },
  }
  pub(crate) enum NodeEvent { Frame(NodeFrame), Ended(NodeEnd) }
  pub(crate) enum NodeEnd { Finished, Failed(PipeWireError) }
  pub(crate) enum PipeWireError { NotLoaded(String), NotConnected(String), Stream(String) }
  pub(crate) struct NodeVideo; // dropping it disconnects and joins the thread
  impl NodeVideo {
      pub(crate) fn start(remote: OwnedFd, node: u32, buffers: Buffers, frame_rate: FrameRate,
          on_event: impl FnMut(NodeEvent) + Send + 'static) -> Result<Self, PipeWireError>;
      pub(crate) fn set_frame_rate(&self, frame_rate: FrameRate);
      pub(crate) fn take_memory_buffers(&self); // renegotiates for `Buffers::Memory`
  }
  ```
  `on_event` runs on the PipeWire loop's thread (named `pipewire-video`). A frame's size is the negotiated format's, cropped by the buffer's crop region when it has one.
- The format offer, state and negotiated-format handling are pure functions over the crate's POD types so they test without a server: `offered_formats(buffers: &Buffers, frame_rate: FrameRate) -> Vec<Vec<u8>>`, `end_of(old: StreamState, new: StreamState) -> Option<NodeEnd>`, `frame_of(format: &VideoInfoRaw, crop: Option<Region>, data: &Data, …) -> Option<NodeFrame>`.

- [ ] **Step 1: Write the failing tests** (Linux, plain):
  - `a_gpu_offer_lists_the_modifiers_and_a_memory_offer_follows_it` (the DMA-BUF format POD first, then the same formats with no modifier).
  - `the_offer_carries_the_largest_frame_rate`.
  - `a_stream_that_errors_ends_as_failed_with_its_text`; `a_stream_that_unconnects_with_no_error_ends_as_finished`; `a_stream_that_pauses_does_not_end`.
  - `a_frame_is_cropped_to_its_crop_region`; `a_buffer_with_no_data_is_skipped` (chunk size 0 and the corrupted flag).
  - Review Focus 1: `a_new_format_gives_frames_of_the_new_size`.
- [ ] **Step 2: Run** on chris-pc `mise exec -- cargo nextest run -p loaf-desktop pipewire_video`. Expected: compile errors.
- [ ] **Step 3: Implement** over `kodecs_pipewire`: `load()`, `MainLoop`, `ContextRc::connect_fd_rc(remote)`, an `InputStream` connected to `node` with `StreamFlags::AUTOCONNECT | MAP_BUFFERS`, `param_changed` answering with the buffer and crop-metadata params, `process` dequeuing the newest buffer and taking its `lease()`. Commands from other threads arrive on `kodecs_pipewire::channel`.
- [ ] **Step 4: Run** the same command, and `mise run lint` on chris-pc. Expected: pass.
- [ ] **Step 5: Commit.**

### Task 5: The portal session, and core's Linux failures

**Files:**
- Modify: `crates/loaf-core/src/calls/share.rs`, `crates/loaf-desktop/Cargo.toml` (`ashpd` feature `screencast`), `crates/loaf-desktop/src/messages.rs`
- Create: `crates/loaf-desktop/src/platform/screen_capture/linux/portal.rs`
- Test: `crates/loaf-core/tests/` beside the macOS share's tests; `messages.rs` has no test

**Interfaces:**
- Produces in core: `ShareError::NoPortal`, `ShareError::Portal { step: ShareStep, text: String }`, `ShareError::PipeWire { step: ShareStep, text: String }`, `ShareError::NotEncoded { text: String }`.
- Produces in the desktop:
  ```rust
  pub(super) struct Picked { pub session: PortalSession, pub remote: OwnedFd, pub node: u32, pub size: Option<(u32, u32)> }
  pub(super) enum NotPicked { Cancelled, Failed(ShareError) }
  pub(super) async fn pick() -> Result<Picked, NotPicked>;
  impl PortalSession { pub(super) async fn closed(&self); } // resolves on the session's `Closed`; dropping the session closes it
  impl From<ashpd::Error> … // through `not_picked(step: ShareStep, error: ashpd::Error) -> NotPicked`
  ```
  `pick` asks for `SourceType::Monitor | Window` (those the portal lists), one source, `CursorMode::Embedded` when offered, `PersistMode::DoNot`.
- `messages::share_error` gains the spec's sentences; `Failed` and `CaptureLost` keep macOS's.

- [ ] **Step 1: Write the failing tests.**
  - Core, with `FakeMediaEngine`: for each new variant, `a_share_that_fails_with_<variant>_leaves_the_call_connected_and_the_share_off` (one parameterised test over the four).
  - Desktop (Linux): `a_cancelled_request_is_not_a_failure` (`ResponseError::Cancelled` → `NotPicked::Cancelled`); `a_missing_portal_is_no_portal` (the D-Bus `ServiceUnknown` and `UnknownInterface` errors → `ShareError::NoPortal`); `any_other_portal_error_keeps_its_text_and_step`.
- [ ] **Step 2: Run** `mise exec -- cargo nextest run -p loaf-core share` on the Mac and the desktop tests on chris-pc. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** both. Expected: pass.
- [ ] **Step 5: Commit.**

### Task 6: The capture behind the seam, and the share sent pre-encoded

**Files:**
- Modify: `crates/loaf-desktop/src/platform/screen_capture.rs` (drop the Linux `expect(dead_code)`), `screen_capture/linux.rs`, `media_engine/share.rs`, `media_engine.rs`, the camera's use of the encoder
- Create: `screen_capture/linux/picture.rs`, `media_engine/share/macos.rs`, `media_engine/share/linux.rs`
- Rename: `media_engine/camera_encoder.rs` → `media_engine/picture_encoder.rs`

**Interfaces:**
- Consumes: Tasks 1, 3, 4, 5.
- `screen_capture/linux.rs`: `SCREEN_SHARING = ScreenSharing::Available`; `ScreenFrame(CapturedPicture)` with `surface()` (the NV12 GPU buffer, or NV12 in memory, as `platform/pixels.rs` gives them) and `into_picture(self) -> CapturedPicture`; `ScreenCapture::{pick, pick_again, set_quality, stop}` as the macOS module's. `pick_again` runs a second `portal::pick`; on `Picked` the new node replaces the old and the old session is dropped; on `NotPicked::Cancelled` nothing changes; on `Failed` the running share is untouched and the failure is logged.
- `screen_capture/linux/picture.rs`: `PictureMaker::open() -> Self` (holds a `GpuConverter` when one opens, and says which `Buffers` to ask for); `make(&mut self, frame: NodeFrame, quality: ShareQuality) -> Result<CapturedPicture, NotMade>`, where `NotMade::TakeMemoryBuffers` asks the stream to renegotiate (logged once) and `target_size(content: Size, resolution: ShareResolution) -> Size` scales to the resolution's rows keeping the shape, both sides even, never above the content. In memory: `yuv_helper::argb_to_nv12` or `abgr_to_nv12` by `RgbLayout`, then `NV12Buffer::scale` when the target is smaller.
- `picture_encoder.rs`: `PictureEncoder::start(config: impl Fn(Size) -> Result<EncoderConfig, EncoderError> + Send + 'static, source: impl EncodedSource, report: impl Fn(NotEncoded) + Send + 'static) -> Result<Self, NotEncoded>`; `send(&self, picture: CapturedPicture)`; `encode_newest_as_keyframe(&self)`. The thread's work is `enum Work { Picture(CapturedPicture), Keyframe }` on the existing one-slot channel; it keeps the newest picture it encoded and, on `Keyframe`, encodes it again with `Keyframe::Forced` (nothing when none was encoded yet). `camera_config` stays the camera's; `share_config(quality: ShareQuality) -> impl Fn(Size) -> …` gives the quality's frame rate and a starting bitrate by the picture's rows (up to 720: 1,500,000; up to 1080: 3,000,000; up to 1440: 5,000,000; above: 8,000,000; times 0.6 at 15 frames a second and 1.5 at 60).
- `share/linux.rs`: the share's picture track is `NativeVideoSource::new_encoded_screen`, published as the camera's is with `TrackSource::Screenshare`; `source.on_keyframe_request` calls `encode_newest_as_keyframe`; a `NotEncoded` report ends the share with `ShareError::NotEncoded`. `share/macos.rs` holds today's `Picture`, `OutgoingFrames` and the VideoToolbox/VP8 choice, moved unchanged.
- `From<NodeEnd>`/`From<PipeWireError>` for `CaptureEnd`: `Finished` → `ByPerson`; `NotLoaded`/`NotConnected` → `ShareError::PipeWire { step: Start, … }`; `Stream` → `step: Capture`. The session's `closed()` → `ByPerson`.

- [ ] **Step 1: Write the failing tests.**
  - `picture_encoder` (both platforms, with the fake encoder and source the camera's tests have): `a_keyframe_asked_for_with_no_new_picture_encodes_the_newest_again` (Review Focus 2); `a_keyframe_asked_for_before_any_picture_encodes_nothing`; `the_share_config_follows_the_quality`'s behaviour through `a_higher_frame_rate_starts_at_a_higher_bitrate` (60 above 30 above 15 for one size); the camera's existing tests still pass.
  - `picture.rs` (Linux): `a_target_never_exceeds_the_content`; `a_target_keeps_the_shape_with_even_sides` (2560 by 1080 at 720 rows → 1706 by 720); `source_keeps_the_content_size_made_even`; `bgrx_is_converted_to_the_same_nv12_as_a_known_picture` and the same for `Rgbx` (a four-quadrant picture against values computed by the test from BT.601 limited range, within 2); `a_smaller_target_is_scaled_in_memory`; Review Focus 3: `a_gpu_frame_that_is_not_converted_asks_for_memory_buffers_once` (a `PictureMaker` with a converter that refuses).
  - `linux.rs` over a fake portal and a fake node stream (traits `PickSource` and `NodeSource`, private): Review Focus 4: `a_closed_second_picker_leaves_the_share_running`; `a_second_pick_replaces_the_node_and_closes_the_first_session`; `a_closed_session_ends_by_the_person`; `a_failed_stream_ends_with_its_error`; `a_closed_first_picker_ends_by_the_person`; `a_quality_change_reaches_the_stream_and_the_next_picture`.
- [ ] **Step 2: Run** on chris-pc `mise exec -- cargo nextest run -p loaf-desktop`; on the Mac the same for `picture_encoder`. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** both, and `mise run lint` on both machines. Expected: pass; the macOS share's tests pass unchanged.
- [ ] **Step 5: Commit.**

### Task 7: The share's sound

**Files:**
- Create: `crates/loaf-desktop/src/platform/screen_capture/linux/sound.rs`
- Modify: `screen_capture/linux.rs` (start it with the share, emit `CaptureEvent::Sound`), `media_engine/share.rs` (publish the sound track on Linux only when the capture has sound)

**Interfaces:**
- Produces: `ShareSound::start(on_sound: impl FnMut(&[i16]) + Send + 'static) -> Result<Self, NoSound>`; `NoSound::{NotLoaded(String), NoSocket(String), Stream(String)}`; dropping it removes the links and the stream. `on_sound` gets 480 frames (960 samples, 48 kHz stereo) at a time.
- Pure functions, tested without a server: `is_shared(node: &NodeProps, own_pid: u32) -> bool` (a node whose `media.class` is `Stream/Output/Audio` and whose `application.process.id` isn't ours; adjusted to Task 2's finding); `links_for(playback_ports: &[Port], capture_ports: &[Port]) -> Vec<(u32, u32)>` (by channel, `FL`→`FL`, `FR`→`FR`, a mono port to both); `TenMs::push(&mut self, samples: &[i16], on_sound: &mut impl FnMut(&[i16]))`.
- The capture stream: `media.class = Stream/Input/Audio`, `node.autoconnect = false`, S16LE, 48000, 2 channels, named "loaf screen share".

- [ ] **Step 1: Write the failing tests** (Linux): Review Focus 5: `loafs_own_playback_is_not_shared` and `a_node_that_appears_later_is_linked` (the registry handler's decision over a list of nodes and ports, through `is_shared` and `links_for`); `a_capture_stream_is_not_shared` (an app's microphone stream); `stereo_is_linked_by_channel_and_mono_to_both`; `sound_of_any_length_is_handed_on_in_ten_ms_pieces` (pushes of 100, 1000 and 860 samples give two calls of 960 and none of the remainder).
- [ ] **Step 2: Run** on chris-pc. Expected: fail.
- [ ] **Step 3: Implement.** A `NoSound` at start is logged with its text and the share goes on with no sound track (spec, "The sound").
- [ ] **Step 4: Run**, and `mise run lint`. Expected: pass.
- [ ] **Step 5: Commit.**

### Task 8: The whole, the specs, the pull request

- [ ] **Step 1:** Desktop tests with `TestAppContext` and the fake engine: `each_linux_share_failure_shows_under_its_banner` (the four variants reach the banner with `share_error`'s text for that error, compared with what the function returns); `the_share_control_is_enabled_on_linux`.
- [ ] **Step 2:** `mise run lint` and `mise run test` on the Mac and on chris-pc; `mise run test:vaapi` on chris-pc. Expected: pass.
- [ ] **Step 3:** Specs: this slice's spec to what was built; the macOS share spec's "Linux: the share control is there, disabled" line; PR 56's spec where it says the share's encoder is libwebrtc's on every platform. Remove the build tree and the scratch crate on chris-pc, and the fork's spike worktree.
- [ ] **Step 4:** `superpowers:requesting-code-review` over every commit; fix what it finds, code shape included.
- [ ] **Step 5:** Ask Chris to push; open the pull request on `claude/hardware-video-codecs` with the card's URL; move the card to Code Review. Hand Chris the spec's six-step list for the AMD machine. Never merge.
