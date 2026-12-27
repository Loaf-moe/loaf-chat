# Hardware Video Codecs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The camera is sent as hardware-encoded H.264 and every received video is decoded in hardware where the machine can, through a new `loaf-codecs` crate with software fallbacks.

**Architecture:** `loaf-codecs` owns every encoder and decoder behind two types, `Encoder` and `Decoder`, each choosing a backend at open (hardware first) and replacing a failed one. LiveKit carries encoded frames both ways: the fork's pre-encoded source for sending, and upstream pull request 1515's pass-through decoder for receiving. The vendored GPUI wgpu renderer learns to draw NV12 from memory and from an imported GPU buffer.

**Tech Stack:** Rust; `kodecs-vaapi`, `kodecs-nvenc`, `kodecs-h264` (Loaf's copy for two patches), `cros-codecs`, `videotoolbox` + `apple-cf`, `vpx-rs`, `dav1d`; the `Loaf-moe/rust-sdks` fork (Rust and its C++ bridge); wgpu 30 in `vendor/gpui-pre-wgpu`.

**Spec:** `docs/superpowers/specs/2026-12-27-hardware-video-codecs-design.md`

## Global Constraints

- Hardware first for every codec, per direction, per machine; software only where the hardware can't (spec, Anti-goals).
- Codecs Loaf receives: H.264, VP8, VP9, AV1. Codec Loaf sends: H.264, Constrained Baseline, no frame reordering, one layer, `simulcast: false`.
- Camera stream: 1280 by 720, 30 frames a second, starting bitrate 1,700,000 bit/s.
- `unsafe` only in `crates/loaf-codecs/src/macos/` and in `vendor/gpui-pre-wgpu` (the buffer import). The workspace's `unsafe_code = "forbid"` can't be lifted per module, so `loaf-codecs` carries its own `[lints]` table: the workspace's, with `unsafe_code = "deny"`, and `#[expect(unsafe_code, reason = "…")]` on the macOS module only.
- C++ changes in the fork are exactly two: the deleted H.265 line and the frame's rotation field. Nothing else in C++.
- No LiveKit, GPUI, kodecs, cros-codecs or VideoToolbox type in `loaf-core`'s public API. `loaf-codecs` depends on none of LiveKit, GPUI or Matrix.
- No timer, retry or queue of ours over what LiveKit runs. LiveKit's log filter is untouched.
- Errors are typed enums with the dependency's error kept whole; conversions are `From` impls; functions are named for what they do; no bool where an enum says more.
- User text lives in `crates/loaf-desktop/src/messages.rs`. The one new line, exactly: `The camera's video can't be encoded: {error}.`
- No test checks a label, bitrate or codec name against its own literal.
- Each kodecs crate and `cros-codecs` is pinned with `=`.
- Commands: `mise exec -- cargo nextest run -p <crate>`, `mise run lint`, `mise run test`. Linux runs go over `ssh -o BatchMode=yes faore@chris-pc sh -s < script` (its login shell is Nushell); one build tree there, removed at the end.
- **Asked of Chris before it happens, every time:** any push; creating `Loaf-moe/kodecs`; the pull requests to kodecs upstream; any `Cargo.toml` commit that moves the rust-sdks pin. A proof in Task 1 that fails goes to Chris; it is never swapped for a copy or a software path.
- Commit messages say what the change does and end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. A hardware encoder that opens and then fails on the first frame (a driver that lies about a profile): the camera keeps sending from the software encoder, starting with a keyframe.
2. A received stream that changes size mid-call (a phone rotating, a share changing window): the decoder follows it and the picture is drawn at the new size.
3. A decoded GPU buffer still being drawn when its decoder is closed (the person leaves mid-frame): the buffer outlives the decoder until the renderer drops it.
4. A truncated or garbage access unit from the network: `DecoderError::Malformed` or a keyframe request, never a panic, on every backend.
5. A track switched off and on again with `set_enabled`: decoding resumes from a requested keyframe, with no stale picture drawn first.

Each has its test in the task that owns the code (Tasks 2, 6, 9, 2, 11).

---

### Task 1: Prove the three unproven pieces

Throwaway spikes under `/private/tmp/claude-501/s/212864578825/scratchpad/` and `/tmp/loaf-codec-spike` on chris-pc. Nothing here is committed except the results written into the spec.

**Files:**
- Modify: `docs/superpowers/specs/2026-12-27-hardware-video-codecs-design.md` (a "Proved" section with each result, date and machine)

- [ ] **Step 1: The double import.** On chris-pc, a small wgpu 30.0.2 program on Vulkan with `Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF`: decode one H.264 frame with `kodecs-vaapi`, take `receive_exported()`, import its one buffer twice through wgpu-hal `texture_from_dmabuf_fd` (Y at layer 0's offset as `R8Unorm`, UV at layer 1's offset as `Rg8Unorm`, each with its pitch), render to an offscreen RGBA target, read it back.
  Expected: the read-back matches `download()` of the same frame converted to RGB, within 2 per channel.
- [ ] **Step 2: `cros-codecs` on radeonsi.** Decode a VP9 and an AV1 sample (made with ffmpeg on that machine) through `cros-codecs` 0.0.6 with frames Loaf allocates through GBM, in `BlockingMode::Blocking`.
  Expected: one picture out per frame in; the picture's bytes match libvpx / dav1d decoding the same sample. VP8 is expected to be refused on AMD: record the error.
- [ ] **Step 3: VideoToolbox AV1 and VP9.** On the Mac, open a `DecompressionSession` for a VP9 and an AV1 sample using the raw calls the spec names. Record whether each is hardware (`VTIsHardwareDecodeSupported`).
  Expected: VP9 decodes; AV1 decodes on an M3 or later and is refused on older chips, with the refusal recorded.
- [ ] **Step 4:** Write the results into the spec and commit it. Any Expected that fails: stop and ask Chris.

---

### Task 2: `loaf-codecs`: types, errors, backend choice and replacement

**Files:**
- Create: `crates/loaf-codecs/Cargo.toml`, `src/lib.rs`, `src/picture.rs`, `src/encoder.rs`, `src/decoder.rs`, `src/error.rs`, `src/backend.rs`

**Interfaces:**
- Produces:
  - `enum Codec { H264, Vp8, Vp9, Av1 }`
  - `struct Size { width: NonZeroU32, height: NonZeroU32 }`, `struct Bitrate(NonZeroU32)` (bits a second), `struct FrameRate(NonZeroU32)`, `struct Timestamp(i64)` (microseconds)
  - `enum Keyframe { Forced, AsNeeded }`
  - `struct EncoderConfig` with `EncoderConfig::new(size: Size, frame_rate: FrameRate, bitrate: Bitrate) -> Self`
  - `struct EncodedFrame { pub data: Vec<u8>, pub kind: FrameKind }`, `enum FrameKind { Key, Delta }`; `data` is Annex B with 4-byte start codes, keyframes carry SPS and PPS
  - `enum CapturedPicture` (variants added by Tasks 6 and 8: `Nv12(Nv12Picture)` on Linux, `PixelBuffer(..)` on macOS); `struct Nv12Picture { size, y: Arc<[u8]>, uv: Arc<[u8]>, y_stride, uv_stride }`; `struct I420Picture` likewise with three planes
  - `enum DecodedPicture { I420(I420Picture), Nv12(Nv12Picture), #[cfg(linux)] GpuNv12(GpuNv12Picture), #[cfg(macos)] PixelBuffer(..) }`
  - `enum Decoded { Picture(DecodedPicture), Pending, NeedsKeyframe }`
  - `Encoder::open(config: EncoderConfig) -> Result<Encoder, EncoderError>`, `encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<EncodedFrame, EncoderError>`, `set_bitrate(&mut self, bitrate: Bitrate)`, `backend(&self) -> BackendName`
  - `Decoder::open(codec: Codec) -> Result<Decoder, DecoderError>`, `decode(&mut self, access_unit: &[u8], at: Timestamp) -> Result<Decoded, DecoderError>`, `backend(&self) -> BackendName`
  - `enum BackendName { VideoToolbox, VaApi, Nvidia, Software }`
  - `struct BackendFailure { pub backend: BackendName, pub error: BackendError }`; `enum BackendError` with one variant per dependency's error type, each held whole, each with `From`
  - `enum EncoderError { NoEncoder { tried: Vec<BackendFailure> }, Failed(BackendFailure) }`
  - `enum DecoderError { NoDecoder { codec: Codec, tried: Vec<BackendFailure> }, Failed(BackendFailure), Malformed { codec: Codec } }`
  - crate-private `trait EncoderBackend { fn encode(..); fn set_bitrate(..); }`, `trait DecoderBackend { fn decode(..); }`, and `type Opener<B> = fn(&Config) -> Result<Box<B>, BackendFailure>`; `Encoder`/`Decoder` hold an ordered list of openers and the one open backend. Tests pass their own list through a `#[cfg(test)]` constructor.

- [ ] **Step 1: Write the failing tests** (in `encoder.rs` and `decoder.rs`, with fake backends):
  - `the_first_backend_that_opens_is_used`: openers [fails, opens A, opens B] → `backend()` is A's name.
  - `no_backend_opening_names_each_failure`: all fail → `NoEncoder { tried }` with one entry per opener, in order.
  - `an_encoder_that_fails_on_a_frame_is_replaced_and_sends_a_keyframe` (Review Focus 1): A's `encode` errors → the same call returns B's frame, and B was asked for `Keyframe::Forced`.
  - `the_last_encoder_failing_is_reported`: only backend errors → `EncoderError::Failed`.
  - `a_decoder_that_fails_is_replaced_and_asks_for_a_keyframe`: A's `decode` errors → `Decoded::NeedsKeyframe`, `backend()` is B.
  - `a_new_decoder_asks_for_a_keyframe_until_it_has_one`: a delta frame first → `NeedsKeyframe`.
  - `garbage_is_malformed_not_a_panic` (Review Focus 4): a backend reporting bad input → `DecoderError::Malformed`, the backend is kept.
  - `a_bitrate_set_before_a_replacement_reaches_the_new_backend`.
- [ ] **Step 2:** Run `mise exec -- cargo nextest run -p loaf-codecs`. Expected: FAIL, the types don't exist.
- [ ] **Step 3:** Implement the types above. The real opener lists are empty until Tasks 3 to 8 fill them, so `Encoder::open` returns `NoEncoder { tried: vec![] }` for now.
- [ ] **Step 4:** Run the tests and `mise run lint`. Expected: PASS, clean.
- [ ] **Step 5:** Commit: "feat(codecs): the codec crate picks a backend and replaces one that fails".

---

### Task 3: Software H.264, both ways

**Files:**
- Create: `crates/loaf-codecs/src/software/h264.rs`, `src/software.rs`, `src/annex_b.rs`
- Modify: `crates/loaf-codecs/Cargo.toml` (`kodecs-h264 = "=0.6.2"`), `src/encoder.rs`, `src/decoder.rs` (the software opener goes last in each list)

**Interfaces:**
- Consumes: Task 2's backend traits.
- Produces: `annex_b::units(data: &[u8]) -> impl Iterator<Item = &[u8]>` (NAL units between 3- or 4-byte start codes); software openers for H.264 encode and decode. The software encoder takes `CapturedPicture::Nv12` (converted once to I420 inside the backend) and on macOS a pixel buffer's locked planes (wired in Task 8).

- [ ] **Step 1: Failing tests:** `a_picture_survives_encode_then_decode` (a 1280x720 gradient; every decoded luma sample within 8 of the source); `the_first_frame_is_a_keyframe_with_its_parameter_sets` (NAL types 7, 8, 5 present); `a_forced_keyframe_is_a_keyframe`; `a_lower_bitrate_makes_smaller_frames` (30 frames at 2,000,000 against 30 at 300,000, total bytes compared); `a_truncated_unit_is_malformed`; `units_are_split_at_three_and_four_byte_start_codes`.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement on `kodecs-h264` (`Rate::Constant`, Constrained Baseline is its only profile; decoder with `reorder` off). Read its source in the cargo registry for exact calls.
- [ ] **Step 4:** Run tests and lint. Expected: PASS. `Encoder::open` now succeeds everywhere.
- [ ] **Step 5:** Commit: "feat(codecs): H.264 encodes and decodes in software".

---

### Task 4: Software VP8, VP9 and AV1 decode

**Files:**
- Create: `crates/loaf-codecs/src/software/vpx.rs`, `src/software/av1.rs`, `crates/loaf-codecs/tests/samples/` (one short stream per codec, 128x72, made with ffmpeg; the command is recorded in `tests/samples/README.md`)
- Modify: `crates/loaf-codecs/Cargo.toml` (`vpx-rs = "=0.2.1"`, `dav1d = "=0.12.1"`), `mise.toml` (`linux-deps`: add `libvpx-dev libdav1d-dev libva-dev`; new task `macos-deps`: `brew install libvpx dav1d`)

- [ ] **Step 1: Failing tests:** for each of VP8, VP9, AV1: `a_sample_stream_decodes_to_its_frames` (frame count and size match the sample; first decoded frame's mean luma within 2 of the value recorded when the sample was made), and `garbage_is_malformed`.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement the two backends; outputs are `DecodedPicture::I420`.
- [ ] **Step 4:** Run on the Mac (after `mise run macos-deps`) and on chris-pc. Expected: PASS on both.
- [ ] **Step 5:** Commit: "feat(codecs): VP8, VP9 and AV1 decode in software".

---

### Task 5: Loaf's copy of kodecs

Ask Chris before creating `Loaf-moe/kodecs` (a fork of moq-dev/kodecs) and before each upstream pull request. Work in `~/code/kodecs`, branch `loaf/call-codecs`.

**Files (in the kodecs copy):** `kodecs-vaapi/src/encode/` (the H.264 config and sequence/picture parameters), `kodecs-nvenc/src/decode/` (the `Codec` enum, caps check, timestamp handling)

**Interfaces:**
- Produces: `kodecs_vaapi::encode::Config::with_profile(self, profile: H264Profile) -> Self` with `enum H264Profile { ConstrainedBaseline, Main }` (default `Main`, as today); Constrained Baseline sets `profile_idc` 66 with `constraint_set1_flag`, CAVLC, no B-frames. `kodecs_nvenc::decode::Codec::{Vp8, Vp9}`.

- [ ] **Step 1: Failing tests** in the copy, in its hardware-test style: `a_constrained_baseline_stream_says_so_in_its_sps` (SPS `profile_idc == 66`, constraint set 1 set, PPS `entropy_coding_mode_flag == 0`); `a_constrained_baseline_stream_decodes_in_software` (through `kodecs-h264`).
- [ ] **Step 2:** Run on chris-pc with `KODECS_VAAPI_DEVICE=/dev/dri/renderD128 cargo test -p kodecs-vaapi --lib -- --ignored`. Expected: the two new tests FAIL.
- [ ] **Step 3:** Implement the profile option. Add the two NVIDIA codec variants following the crate's AV1 arm (hidden and shown-again frames); they have no hardware run here.
- [ ] **Step 4:** Run again. Expected: all pass (the conformance test needs `just fetch` first).
- [ ] **Step 5:** Commit in the copy. Loaf depends on it by `git` + `rev` once Chris has approved the repository and the push.

---

### Task 6: Linux hardware backends

**Files:**
- Create: `crates/loaf-codecs/src/linux.rs`, `src/linux/vaapi_h264.rs`, `src/linux/vaapi_cros.rs`, `src/linux/nvidia.rs`, `src/linux/gpu_picture.rs`
- Modify: `crates/loaf-codecs/Cargo.toml` (linux-only: the three kodecs crates from Loaf's copy, `cros-codecs = { version = "=0.0.6", features = ["vaapi"] }`), `src/encoder.rs`, `src/decoder.rs` (opener order per the spec's table), `mise.toml` (task `test:hardware`: `cargo nextest run -p loaf-codecs --run-ignored ignored-only`)

**Interfaces:**
- Produces: `struct GpuNv12Picture` (`Send + Sync`, holds the exported buffer alive): `size() -> Size`, `fd() -> BorrowedFd<'_>`, `modifier() -> u64`, `planes() -> [GpuPlane; 2]` with `struct GpuPlane { offset: u32, pitch: u32 }`, `download(&self) -> Result<Nv12Picture, DecoderError>`. `CapturedPicture::Nv12`.
- VA-API H.264 encode uses `submit_nv12` with `H264Profile::ConstrainedBaseline`; decode returns `GpuNv12Picture` from `receive_exported()`. `cros-codecs` decoders are handed GBM frames this module allocates, keeping a duplicate of each fd for the picture. NVIDIA decode returns `DecodedPicture::Nv12` from `Buffer::download()`; NVENC uploads with `Buffer::upload`.

- [ ] **Step 1: Failing tests, `#[ignore = "needs a GPU"]`:** `vaapi_encodes_what_software_decodes`; `vaapi_decodes_what_software_encoded` (downloaded picture within 8 per luma sample); `a_stream_that_changes_size_is_followed` (Review Focus 2: 1280x720 then 640x360, both decode at their size); `a_gpu_picture_outlives_its_decoder` (Review Focus 3: drop the `Decoder`, then `download()` still succeeds); `vp9_and_av1_decode_on_vaapi`; `a_codec_the_gpu_lacks_falls_to_software` (VP8 on AMD: `backend()` is `Software`). Not ignored: `a_machine_without_the_libraries_falls_to_software` (opener errors become `BackendFailure`, shown with a missing render node path).
- [ ] **Step 2:** Run `mise run test:hardware` on chris-pc. Expected: FAIL.
- [ ] **Step 3:** Implement. Each backend's open logs its name once at info; a skipped backend logs its failure once at warn.
- [ ] **Step 4:** Run on chris-pc: hardware tests PASS; `mise run test` and `mise run lint` PASS on both machines (CI has no GPU: the ignored tests don't run there).
- [ ] **Step 5:** Commit: "feat(codecs): VA-API and NVIDIA encode and decode on Linux".

---

### Task 7: The macOS backend

**Files:**
- Create: `crates/loaf-codecs/src/macos.rs`, `src/macos/encoder.rs`, `src/macos/decoder.rs`, `src/macos/bridge.rs` (all `unsafe` lives in `bridge.rs`), `src/avcc.rs`
- Modify: `crates/loaf-codecs/Cargo.toml` (macos-only: `videotoolbox = "=0.23.0"`, `apple-cf = "=0.12.0"`, `objc2-core-video` at the version the fork uses)

**Interfaces:**
- Produces: `CapturedPicture::PixelBuffer(CFRetained<CVPixelBuffer>)` and `DecodedPicture::PixelBuffer(CFRetained<CVPixelBuffer>)` (objc2's type, which the fork hands over and GPUI draws); `avcc::to_annex_b(sample: &[u8], length_size: usize, parameter_sets: &[&[u8]], kind: FrameKind) -> Vec<u8>`.
- `bridge.rs` safe functions, each with a `// SAFETY:` argument: `format_description_for_h264(sps, pps)`, `format_description_with_atom(codec, size, atom_name, atom)`, `sample_buffer(data, &format, at)`, `as_apple_cf(&CVPixelBuffer)`, `as_objc2(apple_cf pixel buffer)`, `register_supplemental_decoder(codec)`, `decodes_in_hardware(codec) -> bool`.
- Encoder session: real-time, H.264 Constrained Baseline auto level, frame reordering off, expected frame rate 30, average bitrate from `Bitrate`. Decoder asks for `420v`/`420f` IOSurface-backed output. AV1 opens only when `decodes_in_hardware`; otherwise the opener fails and `dav1d` is next.

- [ ] **Step 1: Failing tests** (run on the Mac; `#[cfg(target_os = "macos")]`): `videotoolbox_encodes_what_software_decodes`; `videotoolbox_decodes_what_software_encoded`; `a_keyframe_carries_its_parameter_sets`; `a_bitrate_change_takes_effect` (bytes over 30 frames fall after lowering); `vp9_decodes_to_a_pixel_buffer`; `av1_is_hardware_or_refused` (matches `decodes_in_hardware`); pure: `avcc_lengths_become_start_codes`, `a_sample_shorter_than_its_length_is_malformed`.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement per Task 1's proof.
- [ ] **Step 4:** Tests and lint PASS on the Mac.
- [ ] **Step 5:** Commit: "feat(codecs): VideoToolbox encodes H.264 and decodes H.264, VP9 and AV1".

---

### Task 8: The fork carries encoded frames in, with rotation

Work in `~/code/rust-sdks`, a new branch `loaf/encoded-receive` from `loaf/video-capture`. Pushing it is asked of Chris.

**Files (fork):** the files of pull request 1515 (fetch its current head: `gh pr checkout 1515 --repo livekit/rust-sdks` into a scratch branch, then merge); `webrtc-sys/src/passthrough_video_decoder.*` or as the PR names them (H.265 line; rotation); `libwebrtc/src/native/peer_connection_factory.rs`; the Rust type of a received frame.

**Interfaces:**
- Produces: `ReceivedEncodedFrame::rotation: VideoRotation`; `PeerConnectionFactory::default()` and `with_options` build with `VideoDecoderBackend::PassThrough`; the supported list is H.264, VP8, VP9, AV1.

- [ ] **Step 1:** Merge the PR's head into the branch and resolve the factory files' conflicts, keeping both sides' options.
- [ ] **Step 2: Failing tests** beside the PR's own: `h265_is_not_offered` (`FormatForTest` loop: no H265 in the supported formats); `a_received_frame_keeps_its_rotation` (the PR's roundtrip harness with a frame marked 90 degrees); `the_default_factory_passes_frames_through`.
- [ ] **Step 3:** Run the fork's tests for `libwebrtc`. Expected: the three FAIL.
- [ ] **Step 4:** Delete the H.265 line; add the rotation field (C++ struct field, set from the frame's rotation where the PR fills the frame; its cxx bridge and Rust field); make pass-through the default in Rust.
- [ ] **Step 5:** Run. Expected: PASS, and the PR's own tests still pass. Commit in the fork.
- [ ] **Step 6:** Ask Chris to push the branch and move Loaf's pin; then change both `rev`s in `Cargo.toml` and its comment, `cargo update -p libwebrtc -p webrtc-sys`, commit: "build: LiveKit's fork hands over encoded video".

---

### Task 9: The renderer draws NV12

**Files:**
- Modify: `vendor/gpui-pre/src/elements/surface.rs` (`SurfaceSource`), `vendor/gpui-pre-wgpu/src/wgpu_video.rs` and its shader, the wgpu device's feature request, `crates/gpui-fork-tests/`

**Interfaces:**
- Produces, in `gpui`: `trait Nv12Planes: Send + Sync { fn width(&self) -> u32; fn height(&self) -> u32; fn plane(&self, index: usize) -> (&[u8], u32); }` (two planes); `VideoStream::nv12_frame(planes: Arc<dyn Nv12Planes>, matrix, range, rotation) -> Result<VideoFrame, _>`; on Linux `trait GpuNv12: Send + Sync { fn width, fn height, fn fd(&self) -> BorrowedFd<'_>, fn modifier(&self) -> u64, fn plane(&self, index: usize) -> (u32 /*offset*/, u32 /*pitch*/) }` and `VideoStream::gpu_nv12_frame(picture: Arc<dyn GpuNv12>, …)`; `fn imports_gpu_buffers(cx) -> bool` (Vulkan with the DMA-BUF feature).
- The shader samples Y from an `R8` texture and UV from an `Rg8` texture for both NV12 sources; I420 stays as it is. The `unsafe` import is one function, `import_plane`, with its safety argument; the frame's `Arc` is held in `StreamTextures` until the next frame replaces it.

- [ ] **Step 1: Failing tests** in `gpui-fork-tests`: `an_nv12_frame_draws_the_same_pixels_as_its_i420` (offscreen render of the same picture both ways, equal within 1); `#[ignore]` on Linux GPU: `a_gpu_nv12_frame_draws_the_same_pixels_as_its_download`; `a_gpu_frame_is_kept_until_replaced` (Review Focus 3: a drop counter on the `Arc`).
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement per Task 1's proof.
- [ ] **Step 4:** Run on the Mac and chris-pc (ignored ones there). Expected: PASS.
- [ ] **Step 5:** Commit: "feat(gpui): the wgpu renderer draws NV12 from memory and from a GPU buffer".

---

### Task 10: The camera is sent through the encoder

**Files:**
- Modify: `crates/loaf-desktop/Cargo.toml` (`loaf-codecs`), `crates/loaf-desktop/src/platform/media_engine/camera.rs`, `platform/camera/linux.rs` (YUYV to NV12 in place of I420; `CameraFrame::picture() -> CapturedPicture`; `surface()` through `nv12_frame`), `platform/camera/macos.rs` (`picture()`), `crates/loaf-core` (the camera's stop causes), `crates/loaf-desktop/src/messages.rs`
- Create: `crates/loaf-desktop/src/platform/media_engine/camera_encoder.rs`

**Interfaces:**
- Consumes: `Encoder`, `CapturedPicture`, the fork's `NativeVideoSource::new_encoded`, `capture_encoded_frame`, `take_keyframe_request`, `take_rate_control_request`.
- Produces: `struct CameraEncoder` owning a thread: `CameraEncoder::start(source: EncodedSource, report: impl Fn(EncoderError) + Send + 'static) -> Result<Self, EncoderError>`, `send(&self, picture: CapturedPicture)` (drops the picture when the thread is still busy with the last one: a bounded channel of 1); `trait EncodedSource: Send { fn capture(&self, frame: &EncodedFrame); fn take_keyframe_request(&self) -> bool; fn take_bitrate(&self) -> Option<Bitrate>; }` implemented for the fork's source and faked in tests. `CameraTrack::new` builds the source with `new_encoded`; publish options are `video_codec: H264`, `video_encoder: PreEncoded`, `simulcast: false`. Core: a new cause on the camera's stop enum beside `CaptureLost`, `NotEncoded { message: String }`, from `EncoderError` through `From` in the adapter.

- [ ] **Step 1: Failing tests:** `a_keyframe_request_makes_the_next_frame_a_keyframe`; `a_bitrate_target_reaches_the_encoder`; `a_frame_rate_target_is_not_applied`; `the_first_frame_sent_is_a_keyframe`; `an_encoder_that_can_never_encode_stops_the_camera_with_its_error` (the report carries `NotEncoded` and the message's text holds the backend's error); `yuyv_becomes_nv12_of_its_size` (replaces the I420 layout test); in core, the cause's presence in the camera's states.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `mise run test` and `mise run lint`. Expected: PASS.
- [ ] **Step 5:** Commit: "feat(calls): the camera is sent as H.264 from Loaf's encoder".

---

### Task 11: Received video goes through the decoders

**Files:**
- Modify: `crates/loaf-desktop/src/platform/media_engine/pictures.rs` (the reader of a received track), `media_engine.rs` where tracks are subscribed
- Create: `crates/loaf-desktop/src/platform/media_engine/picture_decoder.rs`

**Interfaces:**
- Consumes: the fork's `NativeEncodedVideoStream`, `ReceivedEncodedFrame { codec, rotation, data, timestamp, .. }`, `request_keyframe()`; `Decoder`; Task 9's frame constructors.
- Produces: `struct PictureDecoder` owning a thread per drawn track: `PictureDecoder::start(frames: impl EncodedFrames, feed: VideoFeed) -> Self`; `trait EncodedFrames: Send { fn next(&mut self) -> Option<ReceivedFrame>; fn request_keyframe(&self); }`; `fn surface_of(picture: DecodedPicture, stream: &VideoStream, rotation) -> Result<SurfaceSource, _>` (I420 → `frame`, Nv12 → `nv12_frame`, GpuNv12 → `gpu_nv12_frame` when `imports_gpu_buffers`, else its `download()`, logged once; pixel buffer → `SurfaceSource::drawable`). A track's decoder is opened for the first frame's codec and reopened if the codec changes.

- [ ] **Step 1: Failing tests** (fake `EncodedFrames`, software backends): `a_received_stream_is_drawn` (H.264 from the software encoder in, a surface shown on the feed); `a_decoder_wanting_a_keyframe_asks_the_stream`; `a_track_switched_off_and_on_starts_from_a_keyframe` (Review Focus 5: frames stop, resume with a delta → a keyframe is requested and nothing is shown until it arrives); `a_frame_marked_turned_is_drawn_turned`; `a_track_nothing_draws_decodes_nothing`; `a_codec_change_reopens_the_decoder`; `garbage_from_the_network_asks_for_a_keyframe`.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement; remove the decoded-frame reader and `Planes` that it replaces.
- [ ] **Step 4:** `mise run test`, `mise run lint`. Expected: PASS.
- [ ] **Step 5:** Commit: "feat(calls): received video is decoded by Loaf's decoders".

---

### Task 12: Specs, the full gate, and the running app

**Files:**
- Modify: `docs/superpowers/specs/2026-12-24-voice-video-design.md` (the VP8 lines and copies table → a pointer to the new spec), `2026-12-25-screen-share-macos-design.md` (received shares are decoded by `loaf-codecs`), `2026-11-21-rust-rewrite-architecture-design.md` (hardware decode and buffer import are done), the new spec (anything a task decided)

- [ ] **Step 1:** Edit the specs. Commit: "docs: the specs name the codecs video uses".
- [ ] **Step 2:** `mise run lint` and `mise run test` on the Mac; `mise run lint`, `mise run test`, `mise run test:hardware` on chris-pc. Expected: all PASS.
- [ ] **Step 3:** On the Mac: check `pgrep` for the installed Loaf Chat, run the debug build, and ask Chris before joining a call. In a call with a second client: the camera is seen by the other side, the other side's camera and a screen share are seen, in an encrypted call too. Screenshot each. The log names VideoToolbox for both directions.
- [ ] **Step 4:** Hand Chris the spec's six-step list for the AMD machine.
- [ ] **Step 5:** Final whole-branch code review (superpowers:requesting-code-review), fixes, then superpowers:finishing-a-development-branch: with Chris's OK, push and open the PR against `claude/screenshare-macos-1dcc69`; move the Basecamp card to Code Review; tell the coordinator session it has landed.
