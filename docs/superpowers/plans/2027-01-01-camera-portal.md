# The Linux camera through the camera portal: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Linux camera asks the desktop's camera portal for access and reads its frames from PipeWire, and `v4l` is gone.

**Architecture:** `device_access.rs` asks the portal. `platform/camera/linux.rs` opens the portal's PipeWire connection, lists the camera nodes through `kodecs-pipewire`'s registry, and starts session 11's `NodeVideo` on the chosen one. `pipewire_video.rs` learns to ask a node for a camera's NV12 or YUY2 in memory. Each frame becomes the packed `Nv12Picture` the camera gives today.

**Tech stack:** `ashpd` 0.13 (feature `camera`), `kodecs-pipewire` (pinned), `loaf-codecs`, `livekit::webrtc::native::yuv_helper::yuy2_to_nv12`.

**Spec:** `docs/superpowers/specs/2027-01-01-camera-portal-design.md`

## Global constraints

- Rust only. No new dependency; `v4l` is removed. No new system package.
- Workspace lints deny float arithmetic, `as` casts, and unwrap/expect/panic outside tests.
- All app text lives in `crates/loaf-desktop/src/messages.rs`; one sentence, what failed and why.
- Errors are typed variants; conversions are `From` impls; types build themselves.
- No tests of constants or of copy against its own literal. A test asserts on output.
- Every picture states its `Colour`.
- Commit messages say what the change does and end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`. No push without Chris.
- Run cargo through `mise exec --`. Linux code compiles and tests only in Docker:

```bash
docker run --rm -v "$PWD":/work -w /work -v loaf-lx-target:/target -e CARGO_TARGET_DIR=/target -v loaf-linux-cargo:/root/.cargo -v loaf-linux-rustup:/root/.rustup loaf-native-linux:dev cargo nextest run -p loaf-desktop --locked --build-jobs 1 <filter>
```

  (Confirm the mounts against the image on first use; session 11's note names the image and `--build-jobs 1`.)

## Review focus

1. A camera unplugged between listing and starting: the chosen node is gone, and the first camera is captured, as a chosen camera the machine lacks is today. Test in Task 3.
2. NV12 arriving as one buffer holding both planes, and as two buffers: both become frames. Test in Task 1.
3. A node that reports an odd width or height: the chroma plane's size rounds up, and the picture is built or refused, never read past its buffer. Test in Task 1.
4. The portal present but PipeWire's library missing: `CameraError::PipeWire` at `Connect` with its text. No portal and PipeWire not connecting: `CameraError::NoPortalNorPipeWire` with PipeWire's text. Tests in Task 4.
5. The camera list read before access was granted: the portal refuses the connection, and the list is the system default alone (camera present) or empty (none), never an error shown. Test in Task 3.

---

### Task 1: `pipewire_video.rs` asks a camera for NV12 or YUY2

**Files:** modify `crates/loaf-desktop/src/platform/pipewire_video.rs`, `crates/loaf-desktop/src/platform/screen_capture/linux.rs` (its `make_on_event` return), `.../screen_capture/linux/picture.rs` (exhaustive match on `NodeFrame`).

**Interfaces produced:**

```rust
/// What kind of pictures a node is asked for.
pub(crate) enum Asked {
    /// Packed RGB, a screen's: in `Buffers`.
    Screen(Buffers),
    /// A camera's: NV12, then YUY2, in memory, at a fixed rate.
    Camera,
}
// NodeVideo::start's make_on_event: impl FnOnce() -> (Asked, OnEvent)

/// Where `PipeWire` is reached.
pub(crate) enum Remote {
    /// On a connection handed over, as a portal's is.
    Handed(OwnedFd),
    /// The session's own.
    Session,
}
// NodeVideo::start(remote: Remote, ..)

pub(crate) enum NodeFrame<'buffer> {
    Gpu(GpuPicture),
    Memory { layout, size, stride, pixels },          // unchanged
    Nv12 { size: Size, colour: Colour, stride: u32, luma: &'buffer [u8], chroma: &'buffer [u8] },
    Yuy2 { size: Size, colour: Colour, stride: u32, pixels: &'buffer [u8] },
}
```

- `colour` comes from `VideoInfoRaw::color_matrix()` and `color_range()`; unknown matrix is `Matrix::Bt601`, unknown range `Range::Limited`.
- A camera offer: `MediaSubtype::Raw`, size range with default 1280 by 720, `VideoFramerate` a range with default and max `frames_a_second`, min 1; no modifier, no `VideoMaxFramerate`; buffers `MemFd | MemPtr`; no crop meta.
- `AfterEvent::TakeMemoryBuffers` from a camera's handler is `GoOn`.
- The module's doc line no longer says "packed RGB" only.

- [ ] **Step 1: failing tests** in the module's `unit_tests`:
  - `a_camera_offer_names_nv12_then_yuy2_in_memory`: `Offer { asked: Asked::Camera, frames_a_second: 30 }.formats()` has two objects whose `VideoFormat` ids are NV12 then YUY2, none with `VideoModifier`, each with a `VideoFramerate` choice whose default is 30/1.
  - `nv12_in_one_buffer_is_a_frame_of_both_planes`: 4 by 2, stride 8, one plane of 8*2 + 8*1 bytes gives `Nv12` with `luma.len() == 8 + 4` (last row unpadded) and chroma starting at byte 16.
  - `nv12_in_two_buffers_is_a_frame_of_both_planes`: same picture, two planes.
  - `an_odd_sized_nv12_picture_has_chroma_for_its_last_row_and_column`: 3 by 3, chroma rows = 2, chroma row bytes = 4.
  - `a_yuy2_buffer_is_a_frame_of_its_rows`: 4 by 2, stride 10, gives `pixels.len() == 10 + 8`.
  - `a_camera_buffer_shorter_than_its_picture_gives_no_frame`: for NV12 and YUY2, `Err(NoFrame::NotReadable)`.
  - `a_format_with_no_stated_colour_is_bt601_limited`.
- [ ] **Step 2:** run in Docker with filter `pipewire_video`; they fail to compile.
- [ ] **Step 3:** implement. `Offer.buffers` becomes `asked: Asked`; `Format.layout` becomes an enum over `RgbLayout`, `Nv12`, `Yuy2` plus `colour`; `frame_of` takes `&[Plane]`; `hand_over` passes every data of the buffer. Update the share's caller to return `Asked::Screen(..)` and its `NodeFrame` match to treat the camera layouts as a frame it can't read (logged once, as its other unreadable frames are).
- [ ] **Step 4:** Docker, filters `pipewire_video` and `screen_capture`: pass.
- [ ] **Step 5:** commit: "feat(desktop): a PipeWire node can be asked for a camera's NV12 or YUY2".

### Task 2: the portal is asked for the camera

**Files:** create `crates/loaf-desktop/src/platform/portal.rs` (Linux); modify `platform.rs` (module), `screen_capture/linux/portal.rs` (uses the moved check), `device_access.rs`, `media_engine/camera.rs` (`start_camera`'s match), `crates/loaf-core/src/calls/camera.rs`, `messages.rs`, `features/shell/call_toasts.rs` (match arm), `crates/loaf-desktop/Cargo.toml` (`ashpd` feature `camera`).

**Interfaces produced:**

```rust
// platform/portal.rs
/// Whether `error` says nothing answers as the portal asked.
pub(crate) fn is_missing(error: &ashpd::Error) -> bool;   // PortalNotFound, or the bus's four names

// device_access.rs
impl From<Result<(), ashpd::Error>> for Access            // Linux: the camera portal's answer; a missing portal is Allowed
```

- `GuardedDevice::Camera.access()` on Linux: `Camera::new()`, `request_access(Default::default())`, `.response()`; the microphone returns `Allowed` as now. The `expect(dead_code)` on `Access` goes.
- Copy, Linux `cfg` beside the macOS lines: `CAMERA_REFUSED` = "The desktop portal denied loaf access to the camera."; `AccessNotAsked` = "The desktop's portal couldn't be asked for the camera: {text}.".

- [ ] **Step 1: failing tests**: in `portal.rs`, `a_missing_service_interface_or_portal_is_missing` and `any_other_error_is_not_missing` (moved from the share's tests, asserting on `is_missing`); in `device_access.rs` (Linux): `a_granted_request_is_allowed`, `a_cancelled_request_is_refused` (`ashpd::Error::Response(ResponseError::Cancelled)`), `a_missing_portal_is_allowed`, `any_other_portal_error_keeps_its_text` (`PortalError::NotAllowed("x")` gives `NotAsked` whose text contains "x").
- [ ] **Step 2:** Docker, filters `portal` and `device_access`: fail.
- [ ] **Step 3:** implement.
- [ ] **Step 4:** Docker, same filters plus `screen_capture`: pass. On the Mac: `mise exec -- cargo nextest run --workspace --locked`: pass.
- [ ] **Step 5:** commit: "feat(desktop): Linux asks the camera portal for the camera".

### Task 3: the cameras are listed from the portal's PipeWire connection

**Files:** create `crates/loaf-desktop/src/platform/camera/linux/portal.rs`, `.../camera/linux/nodes.rs`; modify `.../camera/linux.rs` (`list` only; capture still `v4l` until Task 4).

**Interfaces produced:**

```rust
// linux/portal.rs
/// What the portal says of cameras to an app it hasn't let in, or has.
pub(super) enum Reach { Open(pipewire_video::Remote), Closed { has_camera: bool } }
pub(super) fn reach() -> Reach;   // blocks on the portal; no portal is Open(Remote::Session)

// linux/nodes.rs
pub(super) struct Node { pub id: u32, pub name: String }
pub(super) struct Nodes(Vec<Node>);
impl Nodes {
    pub(super) fn read(remote: &Remote) -> Result<Self, PipeWireError>;   // registry, until `done`; a handed fd is cloned
    fn of(globals: impl IntoIterator<Item = (u32, Vec<(String, String)>)>) -> Self;
    pub(super) fn listed(&self) -> Cameras;
    pub(super) fn chosen(&self, choice: &CameraChoice) -> Result<&Node, CameraError>;   // NoCamera when empty
}
```

- A node is a camera when `media.role` is `Camera`. Its name is `node.description`, else `node.nick`, else `node.name`. An id seen twice is one camera.
- `Reach::Closed` is any refusal of `OpenPipeWireRemote` that isn't a missing portal; `has_camera` is `IsCameraPresent` (false when it can't be read).
- `list()`: `Open` gives `Nodes::read(..).listed()`; `Closed { has_camera: true }` gives `Cameras::default()` with the select's system default row; `false` or any error gives `Cameras::default()` (errors logged at debug). Check what the select shows for an empty `Cameras` in `call_settings_panel.rs`; if it can't tell "a camera, unnamed" from "none", add that to `Cameras` in core with its own constructor and a core test.
- `read` blocks on the portal with the runtime `screen_capture/linux.rs` uses for `ashpd`.

- [ ] **Step 1: failing tests** in `nodes.rs`: `only_camera_nodes_are_listed`, `a_camera_is_named_by_its_description_then_nick_then_name`, `a_node_seen_twice_is_one_camera`, `the_first_camera_is_the_default`, `a_chosen_camera_that_is_gone_falls_to_the_first`, `no_nodes_is_no_camera`. In `linux.rs`: `a_closed_remote_with_a_camera_lists_the_default_alone`, `a_closed_remote_with_none_lists_nothing` (against the pure function that turns a `Remote`-shaped input into `Cameras`).
- [ ] **Step 2:** Docker, filter `camera`: fail.
- [ ] **Step 3:** implement.
- [ ] **Step 4:** Docker, filter `camera`: pass.
- [ ] **Step 5:** commit: "feat(desktop): Linux lists cameras from the portal's PipeWire connection".

### Task 4: the camera is captured from its PipeWire node, and `v4l` goes

**Files:** rewrite `crates/loaf-desktop/src/platform/camera/linux.rs` (capture); modify `camera.rs` (doc: "Capture through the camera portal and `PipeWire`"), `loaf-core/src/calls/camera.rs`, `messages.rs`, `call_toasts.rs`, `crates/loaf-desktop/Cargo.toml` and `Cargo.lock` (`v4l` out), `loaf-core` fakes and tests that name removed variants.

**Interfaces:**

```rust
// unchanged for callers
pub fn list() -> Cameras;
pub struct CameraFrame;  impl CameraFrame { pub fn picture(&self) -> CapturedPicture; pub fn surface(&self) -> Option<SurfaceSource>; }
pub struct Capture;      impl Capture { pub fn start(choice: &CameraChoice, on_event: impl Fn(Captured) + Send + Sync + 'static) -> Result<Self, CameraError>; }

// loaf-core CameraError, new
#[error("PipeWire failed {camera}: {text}")]
PipeWire { camera: String, step: PipeWireStep, text: String },
```

- `Capture` holds the `NodeVideo`. `start`: `reach()`; `Closed` is `AccessRefused` (with a camera) or `NoCamera`; `Nodes::read`; `chosen`; `NodeVideo::start(remote, node.id, 30, || (Asked::Camera { size: 1280 by 720 }, handler))`.
- On `Remote::Session`, a `PipeWireError::NotLoaded` or `NotConnected` is `CameraError::NoPortalNorPipeWire { text }`; copy: "This desktop has no camera portal (org.freedesktop.portal.Camera), and PipeWire didn't connect: {text}." under "camera didn't start".
- The handler: `Nv12` copies both planes row by row into one packed buffer and builds `Nv12Picture::from_packed`; `Yuy2` converts with `yuy2_to_nv12` as today; `Ended(Finished)` is `Captured::Stopped(Disconnected { camera })`; `Ended(Failed(e))` is `CameraError::PipeWire { step: Capture, .. }`. A frame whose picture can't be built is skipped and logged once for a run.
- `impl From<(camera name, PipeWireError)>`-shaped conversion via a small struct, as `Failure` is today: `NotLoaded` and `NotConnected` at `Connect`, `Stream` at `Capture`.
- Removed from `CameraError` with their copy and match arms: `NotPermitted`, `UnusableFrameSize`, `ShortFrame`, `ThreadNotStarted`. `WrongFormat`, `Failed`, `CameraStep`, `InUse`, `Disconnected`, `SessionRefused`, `StoppedWithoutError` stay (macOS produces them).
- Copy: `PipeWire` at `Connect` = "{camera} couldn't be opened: {text}."; at `Capture` = "{camera} stopped: {text}.".

- [ ] **Step 1: failing tests** in `linux.rs`: `nv12_with_padded_rows_becomes_a_packed_picture` (4 by 2, stride 8: packed bytes are the 8 luma then 4 chroma bytes, colour kept), `yuy2_becomes_nv12_of_its_size` (kept from today), `a_picture_of_odd_size_keeps_its_last_row_and_column` (kept), `a_node_that_goes_away_is_a_disconnected_camera`, `a_pipewire_failure_keeps_its_step_and_text` (`NotLoaded("x")` gives `PipeWire { step: Connect, text: "x" }`; `Stream("y")` gives `Capture`), `a_closed_remote_is_refused_or_no_camera`, `with_no_portal_a_pipewire_that_doesnt_connect_names_both`.
- [ ] **Step 2:** Docker, filter `camera`: fail.
- [ ] **Step 3:** implement; delete the `v4l` code and its tests; remove the `v4l` line from `Cargo.toml`, run `mise exec -- cargo metadata --format-version 1 > /dev/null` to rewrite the lock, and confirm with `git diff Cargo.lock` that only `v4l` and crates only it used left.
- [ ] **Step 4:** Docker: `cargo nextest run --workspace --locked --build-jobs 1` and `cargo clippy --workspace --all-targets --locked -- -D warnings`: pass. Mac: full suite and `mise run lint`: pass.
- [ ] **Step 5:** commit: "feat(desktop): the Linux camera is captured through the camera portal".

### Task 5: specs in line

**Files:** `docs/superpowers/specs/2026-12-24-voice-video-design.md` (Linux capture, permission, the `CameraError` table, copy), `2026-12-27-hardware-video-codecs-design.md` (copies table's Linux camera rows, the MJPEG follow-up's wording), `2027-01-01-camera-portal-design.md` (status: built; anything the build decided).

- [ ] **Step 1:** edit each to say what the code now does.
- [ ] **Step 2:** `grep -rn -i 'v4l\|/dev/video' docs/superpowers/specs crates` shows only history that is marked as such.
- [ ] **Step 3:** commit: "docs: the specs say the Linux camera goes through the camera portal".
