# The Linux camera through the camera portal

Status: approved by Chris, 2027-01-01 ("This is fine."). Card:
https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10638002041

## Why

Flatpak is Loaf's primary Linux distribution. The Linux camera opens
`/dev/video*` through the `v4l` crate, which a Flatpak sandbox can't reach
without `--device=all`. The desktop's camera portal
(`org.freedesktop.portal.Camera`) is the sandboxed route: it asks the
person, then hands over a connection to PipeWire that shows only cameras.

## Goals

- The camera in a call works inside the Flatpak with no device permission.
- One camera path on Linux, in and out of the sandbox, on Wayland and X11.
- Nothing changes after a frame is captured: it is the same packed NV12
  picture `loaf-codecs` encodes and the self view draws.
- No copy or conversion per frame beyond today's one pass.

## Not in this change

- MJPEG and rates above 30 (card 10639003824, Not now). The formats the
  stream offers a camera are one list, where MJPEG is added later.
- UYVY cameras (card 10651044069, Not now; Chris, 2027-01-01: "Add
  another card"). It needs libyuv's `UYVYToNV12` bound in the LiveKit fork.
- A Flatpak manifest. The camera portal needs nothing in it.
- Any change to the UI, the core's camera states, or macOS.

## Decided by Chris

- `v4l` is removed, not kept as a fallback (2027-01-01: "Then yeet"). The
  camera portal doesn't depend on Wayland, so X11 desktops are served.
- A desktop with no camera portal is served by connecting to the
  session's PipeWire directly (2027-01-01: "Portal -> PipeWire fallback").
  A person in the loaf.moe room runs no portal and does run PipeWire.
  Outside a sandbox PipeWire shows its cameras to any app that connects;
  the Flatpak always has the portal. A desktop with neither has no camera
  in Loaf, and says so.

## Proposed and approved (Chris, 2027-01-01)

1. **The dialog appears when the camera is first turned on.** That is
   where the app already asks (`GuardedDevice::Camera.access()` in
   `start_camera`), as on macOS. Until access is granted the portal lists
   no cameras, so the camera select shows the system default alone when
   the portal says a camera is present (`IsCameraPresent`, readable
   without access), and its no-camera text when it says there is none.
2. **Copy** (all in `messages.rs`, Linux only):
   - denied, under "camera blocked": "The desktop portal denied loaf
     access to the camera."
   - no portal and no PipeWire, under "camera didn't start": "This
     desktop has no camera portal (org.freedesktop.portal.Camera), and
     PipeWire didn't connect: <PipeWire's text>."
   - the portal failed otherwise: "The desktop's portal couldn't be asked
     for the camera: <its text>."
   - PipeWire failed: "<camera> couldn't be opened: <PipeWire's text>."
     before frames, "<camera> stopped: <PipeWire's text>." after.

The portal remembers a refusal: later requests are refused with no
dialog until the person changes it in the desktop's settings. The
"camera blocked" banner stays without a settings button on Linux, as
today: there is no one settings page to open across desktops.

## Approaches

1. **Portal, then session 11's `NodeVideo`** (chosen). `ashpd`'s `camera`
   feature for access and the PipeWire connection; `kodecs-pipewire`'s
   registry for the list; `platform/pipewire_video.rs` for frames, with
   camera formats added to what it offers. No new dependency, no build
   package, no language but Rust.
2. `ashpd`'s `pipewire` feature for the list. It pulls freedesktop's
   `pipewire` 0.9 beside `kodecs-pipewire`, needs `libpipewire-0.3-dev`
   on CI, and panics on a failed sync. Dropped.
3. WebRTC's own PipeWire camera capturer in the LiveKit fork. It means
   C++ of ours and frames that skip `loaf-codecs`. Dropped.

## Design

### Access (`platform/device_access.rs`)

`GuardedDevice::Camera.access()` on Linux asks the camera portal
(`Camera::request_access`). The microphone still asks nothing.

| The portal answers | `Access` | The person sees |
|---|---|---|
| granted | `Allowed` | the camera starts |
| `ResponseError::Cancelled` | `Refused` | "camera blocked" |
| nothing answers as the portal | `Allowed`: nothing guards the camera, and PipeWire is asked directly | the camera starts |
| any other error | `NotAsked { text }` | "camera didn't start", the portal's text |

An app outside a sandbox is granted without a dialog; that is the
portal's behaviour, not ours.

### The cameras (`platform/camera/linux.rs` and `linux/`)

- `linux/portal.rs`: where the cameras are reached. With a portal,
  `OpenPipeWireRemote` (fails until access was granted) and
  `IsCameraPresent`; with none, the session's own PipeWire
  (`pipewire_video::Remote::Session`, which `NodeVideo` and the node list
  connect to with no descriptor). A portal that says the app isn't
  allowed (`NotAllowed`) hasn't let it in; any other failure of the
  portal's, a session bus it can't be looked for on included, is
  `AccessNotAsked` with its text when the camera is started, and no
  cameras in the list. The test for "nothing answers as
  the portal" is `platform/portal.rs`'s `is_missing`, which the screen
  share uses too. The portal is asked on a thread of its own, since
  `list()` and `Capture::start` are called where nothing can be awaited.
- `linux/nodes.rs`: the camera nodes on that connection, read once
  through `kodecs-pipewire`'s registry (the nodes whose `media.role` is
  `Camera`, each with its id and `node.description`, or its `node.nick`
  or `node.name` when it has none). On the session's own PipeWire the
  read ends on the connection's first `done`. On the portal's connection
  the cameras are announced a moment after it opens, when the session
  manager lets the connection see them (measured on chris-pc: the first
  `done` at 0.3 ms with no camera, the camera at 1.3 to 1.6 ms), so
  there the read lasts until a camera is announced and then one round
  trip more, for the cameras shown with it. The portal's connection is
  only read on a machine the portal says has a camera
  (`IsCameraPresent`): with none, there is no camera without a read. No
  timer of ours ends the read; a camera the portal reports and PipeWire
  never shows leaves it waiting.
- `list()`: the nodes as `Cameras`, each known by its `node.name` (which
  PipeWire keeps apart for two cameras of one description) and shown by
  its description, the first the default. No state of ours says whether access was granted:
  a connection the portal refuses gives the list before access (above),
  which is `Cameras::Unlisted` in the core when the portal says the
  machine has a camera: the camera select shows "System default" alone
  for it.
- `Capture::start(choice, on_event)`: opens the connection, reads the
  nodes, picks `choice`'s (the first when it is gone), and starts
  `NodeVideo` on it at 30 frames a second. No nodes is `NoCamera`. A
  connection the portal refuses is `AccessRefused` when it says the
  machine has a camera, and `NoCamera` when it says it has none.
  Dropping the capture drops the `NodeVideo`, which disconnects.

### Frames (`platform/pipewire_video.rs`)

The module takes what kind of pictures to ask a node for: the packed RGB
it offers today (screen share), or a camera's, which are NV12 then YUY2,
in memory. `NodeFrame` gains the two camera layouts, lent for the call as
the RGB frame is. GPU buffers are not asked of a camera (PR 56 measured a
kernel bug with them).

The camera turns each into the packed `Nv12Picture` it makes today:

| The camera gives | Per frame |
|---|---|
| NV12 | one copy of its two planes, rows packed |
| YUY2 | one conversion (`yuy2_to_nv12`, as today) |

The picture states its `Colour` from what the node's format says (matrix
and range), and BT.601 limited where it says nothing, as the `v4l` path
defaults today.

### Errors (`loaf-core`, `CameraError`)

- Kept and now also produced on Linux: `AccessRefused`, `AccessNotAsked`,
  `NoCamera`, `Disconnected` (the node went away: `NodeEnd::Finished`),
  `CaptureLost`, `NotEncoded`.
- New: `NoPortalNorPipeWire { text }` (no portal answers and the
  session's PipeWire didn't connect, with PipeWire's text);
  `PipeWire { camera, step, text }` with the
  `PipeWireStep` the share has (`PipeWireError` and `NodeEnd::Failed`
  arrive whole). `camera` is `None` when PipeWire failed before it listed
  the cameras, and the sentence then starts "The camera".
- Removed with `v4l`, having no producer left: `NotPermitted`,
  `UnusableFrameSize`, `ShortFrame`, `ThreadNotStarted`. `CameraStep` and
  `Failed` stay: macOS produces them. A frame shorter than its picture is
  skipped.
- A camera that offers neither NV12 nor YUY2 fails to connect with
  PipeWire's own text. (My call: naming its formats would mean reading
  the node's format list for a case MJPEG support removes.)

### Dependencies and CI

- `ashpd` gains the feature `camera` (no new crates). `v4l` is removed.
- No new system package; the workflow doesn't change.

## Tests

In CI (Linux runner, no camera, no portal), as unit tests:

- each portal answer becomes its `Access`, a missing portal included;
- registry entries become the camera list: only `media.role = Camera`,
  named by description, first is default, a chosen camera that is gone
  falls to the first, none is `NoCamera`;
- a read of the session's own PipeWire waits for its first answer, and
  a read of a portal's connection for a camera's announcement, then one
  answer;
- each answer of the portal's becomes where the cameras are: its
  connection on a machine with a camera, no camera on one without, and
  refused when it doesn't let the app in on a machine with one;
- the camera offer names NV12 and YUY2 in memory and no GPU buffers;
- an NV12 buffer and a YUY2 buffer become frames of their size; a buffer
  shorter than its picture gives none;
- NV12 with padded rows becomes a packed picture; YUY2 converts as today;
- a node that goes away is `Disconnected`; a PipeWire failure keeps its
  step and text.

Hands-on, on the AMD machine, by Chris at the end: camera on and off,
two cameras and switching, unplugging while on. The dialog and the
denied state need the app in a Flatpak, which has no manifest yet.

## Other specs

`2026-12-24-voice-video-design.md` (Linux capture, errors, copy) and the
copies table of `2026-12-27-hardware-video-codecs-design.md` are brought
in line in the same change.
