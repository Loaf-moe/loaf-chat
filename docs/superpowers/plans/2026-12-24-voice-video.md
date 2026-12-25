# Voice Video Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person in a voice channel's call on Loaf Chat desktop can turn their webcam on and off, the others receive it, and the call's pane shows a grid of the people's video and screen shares.

**Architecture:** The GPUI fork in `vendor/` gains `gpui-pre` and a video surface primitive on both renderers (I420 planes drawn by the GPU, pixel buffers kept zero-copy on macOS). `loaf-core`'s `Calls` gains the camera's controls and reports who sends which picture; the `MediaEngine` port carries them out. `loaf-desktop`'s LiveKit adapter captures natively (AVFoundation through safe methods in the `Loaf-moe/rust-sdks` fork, `v4l` on Linux), publishes, and hands frames straight to the views. The shell draws the published wires.

**Tech Stack:** Rust 1.100, `livekit` 0.15.0 with the fork's `libwebrtc`/`webrtc-sys`, `gpui-pre` 0.3.14 (vendored), gpui-component 0.11.0, `objc2-av-foundation`, `v4l`, `macos-privacy`.

**Spec:** `docs/superpowers/specs/2026-12-24-voice-video-design.md`. Its "As the wires draw it" and the design system's component specs (version 1798171132-b6bb, loaded with the `loaf-design` skill: VideoGrid, Segmented, CallSection, Popover, PeopleGrid) are the standard for every look and word.

## Global Constraints

- `unsafe` stays forbidden in the workspace crates. New `unsafe` is written only in `Loaf-moe/rust-sdks` (Rust, behind safe methods) and in the vendored GPUI crates. No new C++.
- No per-frame copy or conversion beyond the spec's "Copies per frame" table.
- A call is always joined with the camera off; a reconnect within a call keeps it as it was.
- The camera captures only while on. A failed start leaves the control off.
- Frames, GPUI types and LiveKit types never appear in `loaf-core`'s public API.
- No timer, retry or queue of ours over LiveKit's or matrix-sdk's.
- All on-screen text lives in `crates/loaf-desktop/src/messages.rs`; errors are one sentence naming what failed and why. No emoji.
- Features draw only with `ui/` components; `ui/` builds on gpui-component.
- The log filter for LiveKit's tokens, TURN credentials and media keys is untouched.
- No test of a label or constant against its own literal.
- Every runnable step is a mise task; `mise run lint`, and the pinned `cargo-nextest` binary when `mise run check` can't find `nextest`. Run single tests while working and the gate once per batch.
- Asked of Chris before it happens: any push (this repo or the fork), the `Cargo.toml` commit that moves the fork's pinned commit or adds a dependency CI must build, joining any room with the debug app.
- The debug app shares data with the installed Loaf Chat: `pgrep` first, never both.

## Review Focus

1. The camera turned on and off quickly, or off while macOS's prompt is open: it ends off, the light is out, and nothing is published after. Test in Task 5 (core) and Task 7 (adapter state).
2. The call ends or is left while the camera is starting: capture stops and no track outlives the connection. Test in Task 5.
3. A picture whose size changes mid-call (a phone rotating, a share resized): the tile keeps drawing at the new shape. Test in Task 2 (a stream's frames of two sizes validate and draw).
4. A stored settings value written before this slice (no camera in it): it loads with the system default camera and the audio settings intact. Test in Task 4.
5. A pane too small for the grid, and a call of one: the layout returns a tile size that is never zero or negative. Test in Task 9.

---

### Task 1: `gpui-pre` in the fork, and the Linux primitive replayed

**Files:**
- Create: `vendor/gpui-pre/` (crates.io 0.3.14, unmodified, its own commit)
- Modify: `Cargo.toml` (`[patch.crates-io]` gains `gpui-pre`), `Cargo.lock`
- Create: `vendor/gpui-pre/src/elements/video_frame.rs`, `vendor/gpui-pre-wgpu/src/wgpu_video.rs`
- Modify: `vendor/gpui-pre/src/elements/{mod.rs,surface.rs}`, `vendor/gpui-pre/src/scene.rs`, `vendor/gpui-pre/src/window.rs`, `vendor/gpui-pre-wgpu/src/{gpui_wgpu.rs,shaders.wgsl,wgpu_renderer.rs}`
- Test: `crates/gpui-fork-tests/tests/integration/video.rs` (added to `main.rs`)

**Interfaces:**
- Produces (in `gpui`): `VideoStream::new()`, `VideoStream::frame(planes: Arc<dyn I420Planes>, matrix: YuvMatrix, range: YuvRange) -> Result<Arc<VideoFrame>, VideoFrameError>`, `trait I420Planes { width, height, plane(index) }`, `SurfaceSource::Frame(Arc<VideoFrame>)` with `From`, `surface(source)` on every platform, `Window::paint_video_frame`.

- [ ] **Step 1:** Copy `gpui-pre-0.3.14` from the cargo registry into `vendor/gpui-pre`, add the `[patch.crates-io]` entry, `cargo build -p loaf-desktop`. Commit: "build: vendor gpui-pre 0.3.14 unmodified".
- [ ] **Step 2:** Port the PoC's `tests/patch.rs` (branch `origin/poc/gpui-video`) into `video.rs`: tight and padded strides accepted; zero, odd and overrunning frames refused with `BadDimensions` / `BadPlane { index }`; both wgpu surface shader variants pass naga validation. Add: two frames of one stream with different sizes both validate, and their generations increase. Run; expect compile failure.
- [ ] **Step 3:** Apply the PoC's `gpui-pre` hunks (`git diff dbf655b origin/poc/gpui-video -- poc/gpui-video/vendor/gpui-pre`; they apply to 0.3.14 with offsets). Replay the `gpui-pre-wgpu` hunks by hand on 0.3.14's `shaders.wgsl` and `wgpu_renderer.rs`; add `wgpu_video.rs` as it is.
- [ ] **Step 4:** Run the fork tests; expect pass. Run `mise run lint`. Commit.

### Task 2: Mirror, rotation, rounded corners and the Metal primitive

**Files:**
- Modify: `vendor/gpui-pre/src/elements/{surface.rs,video_frame.rs}`, `vendor/gpui-pre/src/scene.rs`, `vendor/gpui-pre/src/window.rs`, `vendor/gpui-pre-wgpu/src/{shaders.wgsl,wgpu_video.rs,wgpu_renderer.rs}`, `vendor/gpui-pre-apple/src/{metal_renderer.rs,shaders.metal}`
- Test: `crates/gpui-fork-tests/tests/integration/video.rs`, `apple.rs`

**Interfaces:**
- Produces: `Surface::mirrored(self, bool)`, `Surface::object_fit(ObjectFit)` (exists), corner radii through `Styled::rounded*` on `Surface`; `VideoRotation { None, Quarter, Half, ThreeQuarters }` as a fourth argument of `VideoStream::frame`; `PaintSurface { source, mirrored, rotation, corner_radii, tile_bounds, .. }`. On macOS `SurfaceSource::Surface(CFRetained<CVPixelBuffer>)` keeps working and honours mirror and corners.

- [ ] **Step 1:** Tests: naga validation of the wgpu shader still passes with the new uniform fields; a rotated frame reports swapped width and height for layout (`VideoFrame::display_size`); on macOS, an offscreen Metal render of a known I420 colour-bar frame reads back each bar within ±2 levels (BT.709 limited), and mirrored reads the bars in reverse order (pattern of the existing `apple.rs` tests). Expect failure.
- [ ] **Step 2:** Implement in `gpui-pre`: the `Surface` fields, corner radii clamped to the tile's visible bounds as `img` does for `ObjectFit::Cover`, rotation-aware fit.
- [ ] **Step 3:** wgpu: mirror and rotation as texture-coordinate transforms; corners with the existing `quad_sdf` on `tile_bounds`.
- [ ] **Step 4:** Metal: per-stream Y, U, V `R8Unorm` textures uploaded on a new generation, evicted when not painted; fragment shader with the matrix and range of the frame; the same mirror, rotation and corners, also on the `CVPixelBuffer` path.
- [ ] **Step 5:** Fork tests pass on macOS. Throwaway check, not committed: a window showing four synthetic 720p30 streams, one mirrored, one rounded; screenshot it. If Metal can't draw it, stop and bring Chris what was found. Commit the patch.

### Task 3: Native capture in the rust-sdks fork

**Files (fork `Loaf-moe/rust-sdks`, new branch `loaf/video-capture` from `loaf/audio-volume`):** a capture module for macOS (its home, `libwebrtc` or a crate beside it, decided here by what keeps `objc2` out of `libwebrtc`'s other targets); `libwebrtc/src/video_frame.rs`.
- Modify here: `Cargo.toml` (pinned commit), `Cargo.lock`

**Interfaces:**
- Produces (macOS, all safe): `cameras() -> Result<Vec<CameraInfo { unique_id, name }>, CaptureError>`, `default_camera() -> Option<CameraInfo>`; `CameraCapture::start(unique_id, width, height, fps, on_frame: impl Fn(CapturedFrame) + Send + 'static) -> Result<CameraCapture, CaptureError>`, stopped on drop; `CapturedFrame::native_buffer() -> NativeBuffer` and `CapturedFrame::pixel_buffer() -> CFRetained<CVPixelBuffer>`; `NativeBuffer::retained_pixel_buffer(&self) -> Option<CFRetained<CVPixelBuffer>>`. `CaptureError { InUse, NotFound, Other(String) }`.

- [ ] **Step 1:** Vet `objc2-av-foundation` and `objc2-core-video` at the versions in the lock (features needed, no build script that fetches). Read LiveKit's reconnect path (`rtc_engine`) for whether published local tracks come back after a full reconnect; note the answer in the spec.
- [ ] **Step 2:** Write the capture: `AVCaptureSession` with one `AVCaptureDeviceInput` and an `AVCaptureVideoDataOutput` asked for `kCVPixelFormatType_420YpCbCr8BiPlanarFullRange`, late frames dropped (the output's own setting), delegate on its own dispatch queue.
- [ ] **Step 3:** Point the workspace at the local clone with a path patch (not committed). Throwaway check: capture drawn in Task 2's window through the pixel-buffer path and pushed into a `NativeVideoSource`; confirm the frame's format, that no copy of ours is made, and what format a hardware-decoded frame has (loop the source through a local peer connection if that is cheap, otherwise leave it for the real call and say so).
- [ ] **Step 4:** Ask Chris: OK to push the fork branch and to move the pinned commit. On yes: push, pin, commit `Cargo.toml` and `Cargo.lock`.

### Task 4: Core's camera types, the port and the fake

**Files:**
- Create: `crates/loaf-core/src/calls/camera.rs`, `crates/loaf-core/src/calls/pictures.rs`
- Modify: `crates/loaf-core/src/calls.rs`, `calls/audio.rs` (`AudioSettings` gains `camera: CameraChoice`), `calls/settings.rs`, `ports/media_engine.rs`, `fakes.rs`
- Test: unit tests in `camera.rs`, `pictures.rs`; `crates/loaf-core/tests/integration/calls/devices.rs`

**Interfaces:**
- Produces: `CameraId(String)`, `Camera { id, name }`, `Cameras { cameras: Vec<Camera>, default: Option<String> }`, `CameraChoice { SystemDefault, Camera(CameraId) }`, `CameraState { Off, Starting, On }`, `NotSeen { Backend(CallError), CameraRefused, NoCamera { text }, CameraNotSent { host, text } }`, `PictureKind { Camera, Screen }`, `PictureId(u64)`, `Picture { user, kind, id, own }`, `Pictures` (a watch, as `Voices` is). Port: `MediaEngine::cameras`, `choose_camera`; `MediaConnection::start_camera`, `stop_camera`, `set_share_volume(identity, PlayedVolume)`; `MediaEvent::{CameraSent, CameraNotSent(MediaError), Pictures(Vec<MediaPicture>)}`, `MediaPicture { identity, kind, id }`; `MediaError::{CameraRefused, NoCamera { message }}`; `From<MediaError> for NotSeen`.
- Fake: scripted cameras, a scripted answer to `start_camera`, scripted `Pictures`, and a record of start, stop, choose and share volumes.

- [ ] **Step 1:** Tests: the pure merge `pictures_of(members, per_connection: &[Vec<MediaPicture>], own_identity) -> Vec<Picture>`: one camera and one screen per person at most, the first device's; this device's own camera wins for the account's person and is `own`; join order kept. A stored settings value without a camera loads with `SystemDefault` and its audio values intact; one with a camera round-trips. Expect failure.
- [ ] **Step 2:** Implement the types, the port additions and the fake. Run; pass. Commit.

### Task 5: The camera in a call

**Files:**
- Modify: `crates/loaf-core/src/calls.rs` (`Call` gains `camera: CameraState`, `unseen: Option<NotSeen>`), `calls/active.rs`, `calls/connections.rs`, `calls/sdk.rs`, `calls/own_key.rs` only where the publish gate lives
- Test: `crates/loaf-core/tests/integration/calls/camera.rs` (new, added to `calls.rs`)

**Interfaces:**
- Produces: `Calls::turn_camera_on()`, `turn_camera_off()`, `choose_camera(CameraChoice)`, `cameras() -> Result<Cameras, CallError>`, `pictures() -> Pictures`, `set_share_volume_of(&UserId, PersonVolume)`.

- [ ] **Step 1:** Tests, on `MatrixMockServer` with the fake: a join leaves the camera off even after a call that ended with it on; on starts it on the own backend and the call reads `Starting` then `On`; in an encrypted call it starts only after the first key send finished; off stops it; refused, no camera and a refused track each leave the call connected, `camera` `Off` and the reason in `unseen`, cleared by the next successful start; on while the own backend is down fails at once with `NotSeen::Backend`; on then off before the engine answers ends `Off` with `stop_camera` recorded last; leaving while `Starting` stops it; the own backend dropping and coming back with the camera on starts it on the new connection; `pictures` follows the connections' `Pictures`; a share's level reaches every connection apart from the person's volume, and a person's volume no longer reaches their share; the chosen camera reaches the engine and outlasts a session restart. Expect failure.
- [ ] **Step 2:** Implement. Run the call tests three times for stability. Commit.

### Task 6: Camera access and the Linux capture

**Files:**
- Create: `crates/loaf-desktop/src/platform/camera_access.rs` (as `microphone_access.rs`), `crates/loaf-desktop/src/platform/camera.rs`
- Modify: `crates/loaf-desktop/macos/Info.plist` (`NSCameraUsageDescription`: "loaf uses the camera so the people in your call can see you."), `crates/loaf-desktop/Cargo.toml` (`v4l` for Linux), `platform.rs`

**Interfaces:**
- Produces: `camera_access() -> CameraAccess { Allowed, NotAsked, Refused }`, `request_camera_access().await`, `CAMERA_SETTINGS_URL`; `camera::list() -> Result<Cameras, MediaError>`; `camera::Capture::start(choice: &CameraChoice, on_frame: impl Fn(CameraFrame) + Send + 'static) -> Result<Capture, MediaError>`; `CameraFrame` holds what goes to the video source and what is drawn (macOS: the native buffer and pixel buffer; Linux: one I420 buffer for both).

- [ ] **Step 1:** Vet `v4l` (version, build script, licence). Test (Linux-only, pure): `i420_from(format, bytes, width, height)` converts a YUYV and an NV12 test frame to the expected planes through `yuv_helper`.
- [ ] **Step 2:** Implement: macOS over Task 3's capture at 1280 by 720, 30 fps or nearest; Linux over `v4l`'s mmap stream on its own thread. `CaptureError::InUse` becomes `MediaError::NoCamera` with the camera's name in the message.
- [ ] **Step 3:** `mise run lint` on macOS; the Linux half is compiled by CI and checked by Chris on his machine. Commit. `v4l` is a new CI dependency: ask Chris before the `Cargo.toml` commit.

### Task 7: The LiveKit adapter

**Files:**
- Create: `crates/loaf-desktop/src/platform/media_engine/pictures.rs`, `platform/media_engine/camera.rs`
- Modify: `crates/loaf-desktop/src/platform/media_engine.rs`, `media_engine/voices.rs` only if track sources are read there

**Interfaces:**
- Consumes: Tasks 2, 3, 4, 6.
- Produces: `PictureFrames` (cheap to clone, shared with the shell): `feed(&self, id: PictureId) -> Option<VideoFeed>`, `set_drawn(&self, ids: &[PictureId])`. `LiveKitEngine::picture_frames() -> PictureFrames`. It is a map from a call's pictures to Task 8's `VideoFeed`s and holds nothing else about frames: the adapter writes each track's newest frame into its feed.

- [ ] **Step 1:** Tests (no server): `TrackSource` and track kind to `PictureKind`; LiveKit's rotation to `gpui::VideoRotation`; the camera state holder ends off with no capture when stopped before the access answer arrives, and a start after a stop publishes once (the shape of `MicrophoneMute`'s tests). Expect failure.
- [ ] **Step 2:** Implement: `start_camera` asks access when `NotAsked`, starts capture, creates and publishes the track the first time (`TrackSource::Camera`, SDK defaults) and unmutes after; `stop_camera` mutes and drops the capture. Each remote video track gets a `NativeVideoStream` whose newest frame is stored as a pixel buffer when it has one in NV12 full range, otherwise an `I420Planes` wrapper over libwebrtc's buffer; `Pictures` events from publish, unpublish, mute, unmute and subscription; `set_drawn` calls `set_enabled` on the publications; `set_share_volume` sets the fork's volume on `ScreenshareAudio` tracks and the person's volume skips them.
- [ ] **Step 3:** `mise run lint` and the workspace tests. Commit.
- [ ] **Step 4 (with Chris, his OK for the room first):** a real call with a second client: his camera is seen there; the other side's video arrives (logged frame sizes and codec); off turns the light out; an encrypted room; a blip (network off and on) keeps the camera on. Note the codec and frame formats in the spec. Anything the spec assumed and the call contradicts goes back to Chris.

### Task 8: Components

**Files:**
- Create: `crates/loaf-desktop/src/ui/video.rs`, `ui/video_grid.rs`, `ui/video_tile.rs`, `ui/segmented.rs`
- Modify: `ui/call_section.rs` (camera control, "call settings"), `ui/avatar.rs` only if the 52px size is missing, `ui.rs`
- Test: in each file, `TestAppContext`

**Interfaces:**
- Produces, in `ui/video.rs`, with nothing about calls in it: `VideoFeed::new()` (cheap to clone, `Send + Sync`), `VideoFeed::show(&self, frame: VideoPicture)` from any thread, `VideoFeed::latest(&self) -> Option<VideoPicture>`, `VideoFeed::changes(&self) -> impl Stream<Item = ()>`; `VideoPicture { source: gpui::SurfaceSource, size }`; `Video::new(feed: VideoFeed).fit(Fit).mirrored(bool)` plus `Styled` for corners, an element that draws the feed's newest frame and redraws its own view when one arrives. Any later producer of frames (a played file, a preview) draws by writing into a `VideoFeed` and adding a `Video`.
- Produces: `VideoTile::new(name).video(Option<Video>).fit(Fit).mirrored(bool).speaking(Option<u8>).muted(bool).small(bool).avatar(id)`; `Fit { Fill, Fit }`; `Segmented::new(label, options, chosen).on_change(..)`; `VideoGrid::new(tiles: Vec<GridTile>, side: Vec<GridPerson>, stage: Option<GridTile>)` with `on_secondary_click(id, point)`; `video_grid::layout(pane: Size<Pixels>, tiles: usize) -> GridLayout { columns, tile: Size<Pixels> }`; `CallSection` takes `CameraControl { Off, Starting, On }` and an `on_camera` action.

- [ ] **Step 1:** Tests: `layout` picks the column count giving the largest 16:9 tile that fits for 1, 2, 3, 4, 5 and 9 tiles in a wide, a square and a tall pane, and never returns a zero or negative size in a pane smaller than one tile; the grid puts people without a picture in the side column and a staged share alone in the tile area; a right-click reports the tile's id; Segmented moves with the arrow keys and reports the choice; the camera control shows its three states and is disabled while starting; a `Video` whose feed is shown a new frame redraws, and one with no frame yet draws nothing. Expect failure.
- [ ] **Step 2:** Implement to the VideoGrid, Segmented and CallSection specs, quoting their values. Rename `AUDIO_SETTINGS` to `CALL_SETTINGS` ("call settings") and the element id with its tests. Commit.

### Task 9: The grid and the camera in the shell

**Files:**
- Create: `crates/loaf-desktop/src/features/shell/video_tile_menu.rs`
- Modify: `features/shell/voice_pane.rs`, `audio_panel.rs` (the camera group; rename to `call_settings_panel.rs` with its type), `call_section.rs`, `call_toasts.rs`, `person_volume.rs` only for sharing the volume row, `crates/loaf-desktop/src/messages.rs`, `bridge.rs`/`app.rs` where the engine's `PictureFrames` is handed to the shell
- Test: `crates/loaf-desktop/tests/integration/voice.rs`

**Interfaces:**
- Consumes: `Calls::{pictures, turn_camera_on, turn_camera_off, choose_camera, cameras, set_share_volume_of}`, `PictureFrames`, Task 8's components.

- [ ] **Step 1:** Tests with the fake engine: pressing the camera control turns the camera on and shows on; the picker lists the cameras and chooses one, and reads "No camera" disabled with none; the pane shows the People grid with no pictures, the video grid once one exists, and the People grid again when the last goes; a person without video is in the side column; a share takes the stage with the sharer first in the column; the own tile is mirrored and others' aren't; each tile's popover has the parts the Popover spec lists and fill or fit changes that tile until the call ends; a share's slider reaches `set_share_volume_of`; refused, no camera and a failed start each show their banner (refused with "open settings", staying until the camera starts) and leave the control off and enabled; pictures are marked drawn only while the pane shows them. Break each behaviour once to see its test fail.
- [ ] **Step 2:** Implement. Frames: each tile holds a `Video` over its picture's `VideoFeed`; the shell handles no frame. Words in `messages.rs`, the Linux sentence "This computer has no camera." included. Commit.

### Task 10: Gate, review, the running app, the pull request

- [ ] **Step 1:** `mise run check` (or lint plus the pinned nextest). Move the card to In progress at Task 1 and to Code Review when the PR opens.
- [ ] **Step 2:** superpowers:requesting-code-review over the whole branch, fork patch included: correctness, code quality, performance. Fix every Critical and Important finding and the cheap Minor ones; a second round only on the fixes' diff. Late fixes are reviewed too.
- [ ] **Step 3:** Run the debug app (`pgrep` first). Screenshot each wire state, light and dark, against its board. With Chris, in a room he names: his camera seen, others' video in the grid, a share on the stage, fill and fit, the share's sound level, switching cameras, a refused camera, an encrypted room.
- [ ] **Step 4:** Update the spec with what the build decided. Ask Chris for the push; open the PR on `claude/one-person-rooms` (PR 50) with the card's link; bind it. Quit the debug app, delete scratch files and `target/`.
