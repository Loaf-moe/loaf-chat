# Windows: a text client

Loaf Chat builds and opens on Windows (`x86_64-pc-windows-msvc`) and works
there as a text client: its window with Loaf's title bar and the window
buttons, sign-in, the session in Credential Manager, one copy at a time,
the channel list, reading messages and sending them. It is the first of the
Windows PRs and sits on PR 67 (`claude/auto-update-adf8be`).

## Why

The Rust app runs on macOS and Linux only: on Windows every module of
`loaf-desktop` is compiled out and `main` is empty. Chris wants Windows,
best effort, and will release it first as a simple text client. Nobody on
the project has a Windows machine, so a CI runner builds it and Chris's two
Windows users run what it builds.

## Goals

- `loaf-desktop` and `loaf-core` build for Windows, with their tests, on a
  Windows CI runner on every PR.
- Each run leaves a `loaf-desktop.exe` the two users download and run.
- On Windows the app opens its window, signs in by browser or password,
  restores the session at the next launch, lists spaces and channels, reads
  messages and sends them.
- Nothing changes on macOS or Linux.

## Non-goals

| | Where it goes |
|---|---|
| Joining calls, the microphone, camera, screen share, call settings | The Windows calls sessions |
| Hardware codecs, `loaf-codecs` on Windows | The Windows codecs session |
| Noto emoji on Windows (a patched `gpui-pre-windows`) | With the video patch, in the calls session |
| The updater, an installer, code signing, the exe's icon, `release.yml` | The Windows release session |
| Windows 10, ARM64 Windows | Not planned |

## Anti-goals

- A Windows build that changes what macOS or Linux do, or slows their CI
  job.
- Code for calls on Windows that nothing in this slice runs.
- `unsafe` or FFI of ours. Every Windows API is reached through a crate.

## Constraints

- Nobody can run the app while it is built. "Verified on Windows" means
  built and tested on the runner, plus what the two users report.
- Windows 11, x64, and nothing else: Chris's call. Windows 10 is neither
  built for, tested nor worked around.
- GPUI's Windows backend (`gpui-pre-windows` 0.3.14) is vendored in
  `vendor/gpui-pre-windows` as the fork's fourth crate, with one line
  changed: its renderer fills in `GpuSpecs::imports_gpu_buffers`, a field
  the fork added, as `false`. Crates.io's copy doesn't compile against the
  fork's `gpui-pre` without it. Chris approved vendoring it (2027-01-01).
- Windows refuses to delete a file that is open, and matrix-sdk closes a
  store's last SQLite connection a moment after it reports the store
  closed. So on Windows the core tries a store's delete up to 20 times,
  50 ms apart (`delete_store` in `loaf-core`'s `session/lifecycle.rs`).
  The first run on the runner showed it: a failed sign-in left its store.
- Settings (merged from `rust`, 2027-01-02) work on Windows: the settings
  file is in the data folder, the shortcut is `ctrl-,`, and with no
  updater the screen lists no updates. Reduced motion is read in
  `platform/reduced_motion.rs` beside the other systems' reads. Every
  Credential Manager error arrives as `Other`, so its sentence is
  "Credential Manager failed: <Windows's words>". The scripted-updater
  tests run on Windows too.
- `windows:test` runs past a failing test, so one cold run shows every
  failure.
- The Windows exe links Microsoft's C runtime statically (`+crt-static`
  for the Windows target in `.cargo/config.toml`), so it opens on a PC
  without the Visual C++ redistributable. Chris's call (2027-01-02).
- A release build compiles GPUI's shaders with `fxc.exe` from the Windows
  SDK, so it needs a Windows host. The runner has one.

## Approaches

**Where it is built.** Chris has no Windows machine, which leaves a
cross-compile from the Mac or chris-pc with `cargo-xwin`, or a CI runner.
A cross-compile can only make a debug build: a release build compiles
GPUI's shaders with `fxc.exe`, which runs on Windows. Chris chose the
runner: "Windows build can happen in CI with a windows runner. I have no
access to a windows PC so we'll rely on feedback from my two windows
users." The runner builds the exe the two users run. `cargo-xwin`,
approved by Chris, is a local type-check and lint only, so a compile error
doesn't cost a push and a cold CI run.

**Calls.** Compile LiveKit in now, hide voice channels, or leave LiveKit
out and keep voice channels listed. Compiling it in needs a Windows audio
backend, which is a later session. Hiding the channels hides who is in a
call. Chris chose: LiveKit and `loaf-codecs` are not compiled on Windows,
voice channels list with who is in them, and opening one joins nothing.

**Emoji.** Vendor `gpui-pre-windows` as a fourth fork crate and patch
DirectWrite to draw the embedded Noto, or draw Segoe UI Emoji with GPUI's
text system as it is. Chris chose Segoe UI Emoji for this release; Noto
comes when the calls session patches the crate for video.

**Single instance.** A named mutex (can't tell the running copy to come
forward, and needs `unsafe`), the `interprocess` crate (a new crate for
what tokio has), or tokio's named pipe. Chris approved the named pipe.

## Design

### What is compiled

`loaf-desktop`'s shared dependency table and module gates widen from
"macOS or Linux" to every desktop the app is built for, Windows included.
Left out on Windows, by target table and `cfg`:

- `livekit`, `livekit-signaling`, `sync_wrapper`, `loaf-codecs`: the media
  engine, and with them the LiveKit engine in `platform/media_engine`,
  `platform/camera`, `platform/screen_capture` and `platform/pixels`.
- From `platform/device_access`, the asking: `GuardedDevice` and its
  `settings()` stay, since the call toasts name them, and on Windows
  `settings()` is `None`, as on Linux.

`gpui-updater` stays compiled (it is Rust, and the shell, the update
button and the tests' support name its types), but `updates::start` starts
no updater on Windows: the `Updates` global is never set and the title bar
draws no update button, as in a build made by hand today.

`rustls` stays too. The build may still hold both of rustls's backends
(AWS-LC through matrix-sdk, ring through the updater's `ureq`), and rustls
panics when asked to pick. On macOS and Linux the LiveKit engine names
AWS-LC before it connects; on Windows, where that engine is left out,
startup names it before anything connects. (My call. macOS and Linux keep
their call where it is.)

So nothing on Windows links libwebrtc, `dav1d` or `libvpx`. What it does
link from C: matrix-sdk's bundled SQLite (compiled by MSVC, nothing to
install) and AWS-LC through `aws-lc-rs`, built with its prebuilt NASM
objects (`AWS_LC_SYS_PREBUILT_NASM=1`) so the machine needs no NASM.

GPUI's Windows backend comes in through `gpui-pre-platform` by itself.

`main.rs` calls `loaf_desktop::run` on Windows too, and marks the binary as
a Windows-subsystem program, so no console window opens beside the app.

### The ports on Windows

`platform::ports()` builds, on Windows:

- **Secrets:** `secret_store::Keychain` over
  `windows-native-keyring-store` 1.1.0's `Store` (without its `search`
  feature): generic credentials in Credential Manager, one per key, under
  the service `moe.loaf.chat`, with the crate's default persistence. Its
  errors map through `store_error` as it stands, with no platform
  mapping of Windows's own:

  | From the store | The port's error |
  |---|---|
  | no entry | `None` from `get`, success from `delete` |
  | `NoStorageAccess` (the crate gives it for `ERROR_NO_SUCH_LOGON_SESSION`) | `Unavailable` |
  | `PlatformFailure`, any other Windows error | `Other`, with the crate's text ("Windows error code 5") |

  The crate keeps its error type, which holds the Windows error code,
  private, so the code can't be read without parsing its text, and Loaf
  doesn't parse error text. Windows therefore has no `Denied`: an access
  refusal arrives as `Other` with its code. (My call.)

  Credential Manager holds at most 2,560 bytes per credential and the
  crate stores a password as UTF-16, so a secret is at most 1,280
  characters. A session is about 600. A longer one fails the write with
  the crate's own text, as `Other`.

- **Browser sign-in:** `loopback::Loopback`, the file Linux uses, with no
  change: `frust-auth-session`'s `LoopbackSession` opens the system browser
  on Windows through `ShellExecuteW`. `rand` moves to the table both
  systems share.

- **Media:** a media engine that carries nothing, in
  `platform/media_engine` on Windows, since the core's `Platform` needs
  one. `connect` fails with `MediaError::Other { message: "calls aren't
  built for Windows yet" }`; it lists no audio devices and no cameras;
  `screen_sharing()` is `Unavailable`; the setters do nothing. Nothing in
  the Windows app reaches `connect` (see "Voice channels"). With it comes
  Windows's `PictureFrames`, which holds no picture: `feed` is `None` and
  `set_drawn` does nothing, so the bridge and the shell read it as they do
  elsewhere, without a `cfg` of their own.

### Startup

- **Data folder:** `%APPDATA%\moe.loaf.chat`, from the `APPDATA` variable;
  `AppData\Roaming` under the home folder when it is unset. The sign-in
  spec set this.
- **Device name:** "Loaf Chat on Windows".
- **Window:** the title "Loaf Chat" and `appears_transparent`, which on
  Windows makes GPUI hide the system's title bar and leave the top of the
  window to the app.
- **Quit:** Ctrl+Q, as on Linux. Closing the window quits, as everywhere.
- **Logging, the theme, fonts:** as on the other systems.

### Single instance

A named pipe, `\\.\pipe\moe.loaf.chat.<user>`, where `<user>` is the
`USERNAME` variable (left off when it is unset). Pipe names are shared by
everyone signed in to the machine and the data folder is one person's, so
the name is one person's too.

Before GPUI starts, as on Linux:

1. The app opens the pipe as a client. If that works, or the pipe exists
   and is busy, a copy is running: the connection is the whole message,
   and this process exits.
2. If there is no pipe, the app creates it with tokio's
   `ServerOptions::first_pipe_instance(true)`, which fails if another
   process created it first; that launch goes back to step 1. Two launches
   in the same instant therefore can't both run.
3. Any other error is logged and the app runs without single instance, as
   on Linux.

The copy that holds the pipe waits for connections on a thread of its own
(a current-thread tokio runtime) and brings the window forward at each,
through the same `refocus` the other systems use. At each connection it
creates the pipe's next instance before it closes the connected one, so
the name is never free while the copy runs. tokio gains its `net`
feature; there is no new crate.

`single_instance.rs` becomes a module with a file per system
(`single_instance/unix_socket.rs`, `single_instance/named_pipe.rs`), each
with the same `claim`, `Claim` and `Instance::listen_for_launches`. The
patient claim after a Flatpak update stays with the Unix socket.

Known limit: Windows lets a program bring its window forward only in some
situations. Where it refuses, the taskbar button flashes instead, much as
KDE and GNOME mark the window on Wayland.

### Window chrome

`WindowChrome` on Windows is gpui-component's `TitleBar`, unpainted,
borderless and 44 px tall over the top of the page, as on Linux under
client-side decorations. gpui-component draws the minimise, maximise and
close buttons at the right and marks each as that window control for
Windows's own hit-testing, so hover, press, and the snap layouts
on the maximise button are the system's. The band moves the window and
double-click maximises, also through the system's hit-testing.

A trailing control (the update button, on the systems that have one) sits
before a line and the window buttons, as on Linux. Fullscreen draws no
chrome. There is no desktop detection: every Windows window gets the bar.

What `window_chrome/linux.rs` and Windows share (the bar, the trailing
control before the buttons) moves to where both read it; the Linux desktop
table stays Linux's.

### Voice channels

Voice channels list in the channel column with who is in each call, live,
as elsewhere: that is Matrix state and needs no media.

On Windows, opening a voice channel's row shows its pane and joins
nothing. The pane has one line under its header, above the people, in the
caption style and the muted tone:

> Calls aren't on Windows yet.

The shell decides both in one place: a function in `platform` that says
whether this build carries calls (false on Windows, true elsewhere),
which the shell reads before it joins and when it builds the pane.
`VoicePane` takes the line as a value it is given, like its other
contents, and draws it with `Text`.

Nothing else of calls can be reached: the call section, its toasts and the
settings panel draw only for a call this device is in.

### Emoji

On Windows the emoji font file is not embedded (the binary is about 10 MB
smaller for it) and `fonts::EMOJI` names "Segoe UI Emoji", so every text
style's fallback is the system's colour emoji font. Lora, Outfit and IBM
Plex Mono are embedded as everywhere.

### Reduced motion

`ui/motion/reduced.rs` on Windows reads WinRT's
`UISettings::AnimationsEnabled` (the "Animation effects" switch in
Settings, Accessibility) through the `windows` crate at the version GPUI
links (0.62), with the one feature that holds it. It is read when the
window opens and each time it becomes active, as on macOS. When the call
fails, motion stays as it is and the reason is logged.

### Copy

New lines, Windows only. Chris approved the first three when asked, and
the last two with this doc.

| Where | macOS and Linux | Windows |
|---|---|---|
| Heading, secrets can't be opened | couldn't open your keychain | couldn't open Credential Manager |
| Restore, `Other` | Your keychain failed: {message}. | Credential Manager failed: {message}. |
| Voice pane | (none) | Calls aren't on Windows yet. |
| Restore, `Unavailable` | Your keychain is locked or not running. | Credential Manager has no store for this Windows session. |
| Sign-in kept, `Unavailable` | Couldn't save your sign-in: your keychain is locked. | Couldn't save your sign-in: Credential Manager has no store for this Windows session. |

The `Denied` lines keep their wording and are never shown on Windows,
which has no `Denied` (see "The ports on Windows"). "Credential Manager
access was denied.", which Chris approved, is therefore not used.

`Unavailable` on Windows is `ERROR_NO_SUCH_LOGON_SESSION`: the session the
app runs in has no credential set (a service or network logon), which is
what the line says.

### Mise and CI

New mise tasks, each one cargo command, naming the two crates because the
whole workspace does not build on Windows (`loaf-codecs` links `dav1d` and
`libvpx`):

| Task | Runs |
|---|---|
| `windows:lint` | `cargo clippy -p loaf-core -p loaf-desktop --all-targets --locked -- -D warnings` |
| `windows:build` | `cargo build -p loaf-desktop --release --locked` |
| `windows:test` | `cargo nextest run -p loaf-core -p loaf-desktop --locked --no-fail-fast` |
| `windows:test:keychain` | The round trip through the real Credential Manager, which is an ignored test everywhere |
| `windows:check` | The lint, cross-compiled from macOS or Linux with `cargo xwin clippy --target x86_64-pc-windows-msvc` |

`cargo-xwin` is a mise tool (`github:rust-cross/cargo-xwin`), installed as
a prebuilt binary so no job compiles it. The Rust toolchain in `mise.toml` gains the
`x86_64-pc-windows-msvc` target. `windows:check` downloads Microsoft's CRT
and SDK headers the first time, under Microsoft's licence, and needs
LLVM's `clang-cl`, `lld-link` and `llvm-rc` on the machine (GPUI's build
script compiles a Windows manifest for a Windows target).

`ci.yml` gains a second job, `windows`, beside `linux`, on every pull
request and every push to `rust`:

```yaml
windows:
  runs-on: windows-latest
  timeout-minutes: 90
  env:
    AWS_LC_SYS_PREBUILT_NASM: 1
  steps:
    - uses: actions/checkout@v4
    - uses: samypr100/setup-dev-drive@v4
      with:
        drive-size: 4GB
        env-mapping: |
          TMP,{{ DEV_DRIVE }}
          TEMP,{{ DEV_DRIVE }}
    - uses: jdx/mise-action@v5   # v2 unpacks mise with unzip, which the runner lacks
    - run: mise run vendor:backdate
      shell: bash
    - uses: Swatinem/rust-cache@v2
      with:
        save-if: ${{ github.ref == 'refs/heads/rust' }}
        cache-on-failure: true
        cache-workspace-crates: true
        key: vendor-${{ hashFiles('vendor/**') }}
    - run: mise run windows:lint
    - if: ${{ !cancelled() }}
      run: mise run windows:build
    - if: ${{ !cancelled() }}
      run: mise run windows:test
    - if: ${{ !cancelled() }}
      run: mise run windows:test:keychain
    - if: ${{ !cancelled() }}
      uses: actions/upload-artifact@v4
      with:
        name: loaf-chat-windows
        path: target/release/loaf-desktop.exe
```

- The cache is saved from `rust` only, as the Linux job's is. Until this
  stack lands on `rust` every Windows run is cold. The cold time is
  measured on the first run and written into the job's comment with the
  timeout it justifies; the cached time can only be measured after the
  stack lands, against the five-minute budget.
- The vendored GPUI comes from the cache. Cargo rebuilds a crate in the
  repo when its files are newer than the cached build, and a checkout makes
  every file new, so `vendor:backdate` dates the vendored files 2000. The
  cache's key carries the vendored files' hash, so a build is only reused
  with the files it was built from. Without this the vendored GPUI and the
  five crates built on it recompiled in every run, three minutes each for
  the release build and the tests' build.
- The job doesn't fetch every crate first: Cargo fetches what Windows
  needs as it builds, and the cache holds those.
- A failing test keeps the cache: a cold run is an hour of building.
- The tests' temp folder is on a Dev Drive. The runner's own drives are
  slow at many small writes (actions/runner-images#7320), so a test that
  creates a Matrix store took 2 to 7 seconds there, and the whole run ten
  minutes against Linux's one.
- The upload is the build the two users run: a zip holding
  `loaf-desktop.exe`, kept for GitHub's default 90 days. It is unsigned,
  so SmartScreen warns and they choose "More info", then "Run anyway".
  Downloading it needs a GitHub login that can read the repo.
- The Linux job's steps are not touched. Its `mise install` now also
  fetches the Windows target's standard library and the `cargo-xwin`
  binary, two downloads; the time they add is measured on the first run
  and, if it is more than a few seconds, they move out of `[tools]` into
  the `windows:check` task. `release.yml` is not touched.

### Tests

Written first, each failing before its code.

- **Data folder:** `APPDATA` holds the data; without it the data is in
  `AppData\Roaming` under home.
- **Secrets:** the existing `store_error` tests, now run on Windows too
  (`NoStorageAccess` is `Unavailable`, anything else keeps its words); the
  existing round trip through the real store, tried against Credential
  Manager on the runner. If the runner's session has no credential store,
  it stays a test run on request and the report says it never ran.
- **Single instance:** the first claim creates the pipe; a second claim
  finds it running; a later launch reaches the first; a claim after the
  holder has gone creates it again. Each test uses a pipe name of its own.
- **Loopback:** the existing tests, now run on Windows too.
- **Window chrome:** the bar is there on the sign-in page; fullscreen draws
  none; a trailing control sits before the window buttons.
- **Voice channels:** opening a voice channel's row joins no call and its
  pane shows the line; on macOS and Linux the pane has no such line and
  the row joins (the existing tests).
- **The engine that carries nothing:** `connect` fails with its message;
  `screen_sharing` is `Unavailable`.
- **Reduced motion:** reading takes the system's setting (the macOS test's
  shape).
- **Integration tests:** `tests/integration` runs on Windows too, without
  `voice`, `video`, `share` and `updates`.

The Windows-only tests run only on the runner. If GPUI's test window can't
run on the runner (no one has tried it), the tests that need a window are
left out on Windows and the report names them.

What no test covers, and the two users are asked to check: the window
opens and draws; the title bar moves, maximises, snaps and closes;
browser sign-in comes back to the app; password sign-in; the session
survives a restart; a second launch brings the window forward; channels
list; messages read and send; emoji draw in colour; a voice channel shows
its line.

## Absent on Windows in this build

Joining calls, the microphone, camera, screen share and call settings;
hardware codecs; Noto emoji (Segoe UI Emoji instead); automatic updates;
an installer, a signed binary and the exe's icon.

## Left to the builder

- How the module gates and target tables are spelled.
- Where the chrome code Linux and Windows share lives.
- The name of the function that says whether the build carries calls, and
  of the engine that carries nothing.
- Whether `windows:check` runs on the Mac or on chris-pc, by which has
  LLVM's tools.
- What to do with anything that turns out not to compile on Windows: a
  fix inside this slice's files is the builder's; anything that needs a
  new crate, a fork or a dropped feature goes back to Chris first.
