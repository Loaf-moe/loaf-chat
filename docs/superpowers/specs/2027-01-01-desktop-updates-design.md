# Loaf Chat: desktop updates and the Rust release

The Rust desktop app learns that a newer release exists and gets onto it, on
macOS and on Linux. There is no Rust release to update to today, so this
slice also builds the release: a tag on `rust` builds, signs and publishes the
macOS and Linux builds and points get.loaf.moe at them.

It amends the architecture spec
(`2026-11-21-rust-rewrite-architecture-design.md`), which listed "desktop
updates" and "releases" as two later slices and an `Updater` port in the core.
Both slices are this one, and the port is dropped (see "No core port").

## Decided by Chris (2027-01-01)

| Question | Answer |
|---|---|
| Scope | The updater and the Rust release pipeline, in this slice |
| Where releases publish | get.loaf.moe, taking over from the Dart app. Nothing moves until the first Rust tag is pushed |
| Signing | The secrets already in the GitHub `release` environment are reused |
| Mac build | Apple silicon only |
| Mac sandbox | Unsandboxed: Developer ID, hardened runtime, notarised |
| Linux outside Flatpak | An AppImage that replaces itself |
| Linux under Flatpak | The Flatpak portal installs the update, then Loaf offers the restart |
| Settings › updates | Not in this slice. It arrives with the settings screen |
| How it is built | The `gpui-updater` crates (approach A below) |

## Goals

- A running release build finds a newer release without being asked,
  downloads and verifies it quietly, and offers one action: restart.
- An update nobody restarts into goes in when the app next quits.
- Pushing a tag on `rust` is the whole release.
- The first Rust release moves installed Dart copies (macOS, Flatpak,
  AppImage) onto the Rust app through the update they already check for.

## Not in this slice

| Left out | Why |
|---|---|
| Settings › updates, and "check now" | No settings screen yet |
| Windows | The Rust app has no Windows build. Dart installs on Windows stay on their last Dart build |
| Intel Macs | Decided above. An Intel Mac on the Dart app is offered nothing newer |
| Delta updates, channels, rollback, a forced minimum version | Nothing uses them |
| iOS | Phones update through TestFlight |
| Data migration from the Dart app | The rewrite starts fresh; people sign in again |

Anti-goals: an update notice for something not yet verified on disk; a
failure the person can do nothing about shown as if they could; a Sparkle
window on the normal path; a hand-made or debug build that updates itself.

**Sparkle's own windows.** `gpui-updater-sparkle` runs Sparkle's standard
driver and cannot swap in a silent one. The normal path (quiet download, our
popover, restart) shows nothing of Sparkle's; a rare prompt of its own, such
as an administrator password, is accepted. *(Decided by Chris.)* The hand
test on the Mac confirms the normal path is silent.

## Approaches

**A. The `gpui-updater` crates (chosen).** One `Updater` entity the UI
observes, with a different backend per platform: Sparkle 2 on macOS through
`gpui-updater-sparkle`, the crate's own engine for the AppImage, and a driver
of ours over the Flatpak portal. `gpui-updater-release` embeds and signs
Sparkle and writes the signed feed. Costs: the crates are young (0.5.4, one
maintainer), so they are pinned exactly and read before use; the engine does
not poll, so one timer of ours asks the AppImage backend to check; a second
HTTP client (`ureq`) joins the build.

**B. Bind Sparkle ourselves and port the Dart AppImage updater.** Our own
`unsafe` Objective-C calls and our own download, verify and swap code, for the
same result. Rejected: "crates before unsafe".

**C. One engine everywhere, no Sparkle.** Not the Mac's real mechanism: a
standard user cannot replace an app in /Applications that way, and installed
Dart copies already trust the Sparkle feed. Rejected: "native first".

Checked: `gpui-updater-pre` 0.5.4 and `gpui-updater-sparkle` 0.5.4 build
against the vendored GPUI fork (a scratch crate with the same
`[patch.crates-io]`, 2027-01-01).

## What the person sees

Everything here is the Updates page of the wires. Nothing new is drawn.

| State | Title bar | Popover (opens on click) |
|---|---|---|
| Nothing newer, or checking | No update button | |
| Downloading | Update button, active | "loaf 0.2.1", "downloading", a Progress bar with the percentage (indeterminate on macOS) |
| Ready | Update button, accent | "loaf 0.2.1 is ready", primary button "restart to update" |
| Flatpak cannot install it from inside the app | Update button, accent | "loaf 0.2.1 is available", "loaf is installed with Flatpak. Use `flatpak update` to update it." |
| A failure the person should know of | No change to the button | A danger Banner (see "Failures are quiet") |

- **Flatpak reading of the wires.** When the portal installs the update,
  Flatpak shows the same "is ready / restart to update" popover as every other
  build. The "use `flatpak update`" popover is what shows when the portal
  refuses (a release that adds a permission). *(Confirmed by Chris.)*
- **macOS has no percentage.** Sparkle does not report download progress,
  so on macOS the downloading popover shows an indeterminate progress bar.
  *(Decided by Chris.)* Progress has no such state today; the design system
  session was briefed on 2027-01-01 and specs and draws it. The Mac's
  downloading state is built once that lands.
- **Restart leaves the call first**, the way quitting does, then installs and
  relaunches. *(My call.)*
### Failures are quiet

Chris: be quiet about it; people can be offline and the offline banner
already says so. A network failure and a download that fails its signature
are different things and are not treated alike.

- **Silent, logged, retried at the next check:** the feed or the download
  cannot be reached, or the server answers with an error. The drawn "The
  update server had a problem" banner is not built.
- **A danger Banner at the top of the main pane**, dismissible, shown once
  per version, for the rest *(split and copy proposed; Chris to approve)*:

| What happened | Title | Body |
|---|---|---|
| The download does not match its signature or hash | "couldn't verify loaf 0.2.1" | "The download didn't match its signature, so loaf didn't install it." |
| The AppImage's folder cannot be written | "couldn't download loaf 0.2.1" | "loaf can't write to the folder its AppImage is in." |
| "restart to update" was pressed and the install failed | "couldn't install loaf 0.2.1" | "loaf will try again the next time it quits." |
| The Flatpak portal reported a failed install | "couldn't install loaf 0.2.1" | "Flatpak reported an error installing it." |

The rows are told apart by `ErrorKind` and by which step failed, never by
an error's text.

## In the app

### Dependencies

- `gpui-updater-pre = "=0.5.4"` and `gpui-updater-sparkle = "=0.5.4"`, each
  with a comment saying the version was read.
- `ashpd` gains its `flatpak` feature (one small dependency, `serde_repr`).

### Which build updates how

The app builds one value at startup that is either an `Entity<Updater>` or
nothing, and the title bar reads it.

| The running build | Backend |
|---|---|
| Not stamped with a release version (debug, `cargo run`, `mise run bundle`) | None. No update button, ever |
| macOS, in a bundle that embeds Sparkle | `SparkleDriver`, with `StagedUpdatePolicy::HostRelaunches` |
| Linux with `FLATPAK_ID` set and the Flatpak portal at version 2 or later | Our `FlatpakDriver` |
| Linux with `APPIMAGE` set | The engine: `AppcastSource` on the feed, the Sparkle public key |
| Anything else | None |

- **The release stamp.** The release build sets `LOAF_VERSION` at compile
  time; the app reads it with `option_env!` into a type that only exists when
  it is set. A build without it has no updater and shows the workspace
  version nowhere new. *(My call.)*
- **Feed and key** are constants in the app: `https://get.loaf.moe/appcast.xml`
  and the Sparkle public key from `tool/release/keys/sparkle.pub`. On macOS
  Sparkle reads the same two from `Info.plist`.

### When it checks

| Backend | Who decides when |
|---|---|
| Sparkle | Sparkle: `SUEnableAutomaticChecks`, `SUAutomaticallyUpdate`, `SUScheduledCheckInterval` 3600. No code of ours |
| Flatpak | The portal's update monitor signals on its own |
| AppImage | A timer of ours: at launch, then every hour, skipped while an update is staged. Finding one starts `download_and_install_on_quit` at once |

### The Flatpak driver (the updater code that is ours)

An `UpdateDriver` over `ashpd::flatpak`:

- `start`: create an update monitor and listen for `UpdateAvailable`.
  - `local-commit` differs from `running-commit`: the system already
    installed it. Report ready.
  - `remote-commit` differs from `local-commit`: report found, call
    `Update()`, follow `Progress` (running: downloading with the portal's
    percentage; done: ready; failed: failed).
  - `Update()` refused with `org.freedesktop.DBus.Error.NotSupported` (the
    release asks for a new permission): stay at "available", which the UI
    draws as the `flatpak update` popover.
- `relaunch`: the portal's `Spawn` with the latest-version flag, then quit.
- `check`: nothing. The portal keeps its own schedule.
- **The version** comes from the feed, because the portal speaks in commits.
  If the feed cannot be read the update still installs, and the notice waits
  until a later try reads the version. *(My call: no versionless copy.)*
- The driver talks to the portal through a small trait so tests can stand in
  a fake: there is no session bus on the Mac or in CI.

### UI

- `features/shell`: an update button in the title bar row and its popover,
  drawn with `ui/` components only (`IconButton`, `Popover`, `Progress`,
  `LoadingLoaf`, `Button`, `Banner`). The Lucide `refresh-cw` icon joins the
  icon set.
- The feature maps `(backend, UpdateStatus)` into its own small enum of the
  five rows in "What the person sees", so the view never matches on raw
  status.
- All text goes where the branch keeps on-screen text (`messages.rs`).

### No core port

The architecture spec put an `Updater` port in `loaf-core`. Updating touches
no Matrix state and the whole of it is platform and UI, which the layers rule
gives to the app. The port's row is removed from the architecture spec in
this change. *(My call.)*

## The release

### Cutting one

`mise run release` tags the tip of `origin/rust` and pushes the tag, as
`main`'s does for `origin/main`. The first Rust tag is `v0.2.0`.

- **The tag is the version name.** A tag that is not on `rust` fails the run.
- **The build number is 1000 plus the commit count on `rust`.** Sparkle and
  the Dart AppImage updater compare build numbers, the last Dart build is 550
  and `rust` (an unrelated history) is at about 430. The offset keeps every
  Rust build above every Dart build, for good. *(My call.)*
- There are no more Dart builds, so `main` and its release workflow are left
  alone. *(Decided by Chris.)* A `v*` tag pushed on `main` after this would
  write the Dart feeds back over these.

### Files, all new on `rust`

| Path | What |
|---|---|
| `.github/workflows/release.yml` | Runs on `v*` tags only, in the `release` environment. Every step is a `mise run release:*` task |
| `tool/release/*.sh` | One script per task, taken from `main`'s and cut down to the Rust build. Linted by `mise run lint` (shellcheck, shfmt) |
| `tool/release/keys/sparkle.pub`, `flatpak.asc` | Public keys, copied from `main` |
| `crates/loaf-desktop/macos/Loaf Chat.entitlements` | Microphone and camera, for the hardened runtime |
| `crates/loaf-desktop/linux/moe.loaf.chat.yml`, `.metainfo.xml`, `.svg` | The Flatpak manifest and what it installs |
| `crates/loaf-release` | The feed writer: a binary over `gpui-updater-release` 0.5.4's library |
| `mise.toml` | The `release*` tasks |

**Language.** The release steps are bash scripts, as on `main` and as the
hooks on this branch are. *(Bash approved by Chris for these.)* The feed is
written by Rust: the `gpui-updater-release` command cannot put the DMG and
the AppImage in one appcast, its library can, so a small workspace binary
(`crates/loaf-release`, never linked into the app) writes `appcast.xml` and
`latest.json` and signs both.

### Jobs

| Job | Runner | Does |
|---|---|---|
| `version` | `ubuntu-latest` | Checks the tag; prints the version name and build number |
| `macos` | `macos-latest` (Apple silicon) | Release build; bundle; embed and sign Sparkle; sign the app with Developer ID and the hardened runtime; DMG; notarise and staple |
| `linux` | `ubuntu-24.04` | Release build; one app folder with the binary and the libraries it needs; the AppImage from that folder |
| `flatpak` | `ubuntu-latest`, Flatpak container | Commits the same app folder to the signed Flatpak repo, on top of what gh-pages holds |
| `publish` | `ubuntu-latest` | Only if all passed: the feed, the GitHub Release, then gh-pages |

- **The macOS runner** is used by this workflow only, on tags. `ci.yml` is
  untouched: tests only, one Linux runner.
- **A cold release build** takes 20 to 40 minutes per platform; nothing is
  cached between tags.
- **The bundle carries every library that is not the system's** (libvpx and
  dav1d on both platforms), signed on macOS.
- **The AppImage needs glibc 2.39** (Ubuntu 24.04, Fedora 40, current Arch),
  because the build needs libraries Ubuntu 22.04 does not have. *(My call.)*

### macOS

- `Info.plist` is stamped with the version and build, and
  `gpui-updater-release sparkle embed` writes `SUFeedURL`, `SUPublicEDKey`
  and the three checking keys and copies the pinned, checksummed
  `Sparkle.framework` in.
- Signed inside out: Sparkle's helpers and framework
  (`sparkle codesign`), the bundled libraries, then the app with
  `--options runtime` and the entitlements file. No provisioning profile.
- `sparkle verify` and `codesign --verify --strict` gate the DMG; the gates
  also check the version, the build, Developer ID and the hardened runtime.
- The DMG is signed, notarised with the App Store Connect key, and stapled.

### Linux

- **Flatpak** (`moe.loaf.chat`, branch `stable`, the same remote): packages
  the folder CI built, on `org.freedesktop.Platform`. Its permissions are
  declared once, up front: network, IPC, Wayland with X11 fallback, DRI,
  PulseAudio, all devices (as the Dart build has), plus the Secret Service
  and PipeWire, which the Rust app needs.
- **The first Rust Flatpak adds permissions**, so the Dart app's in-app
  update refuses it. Flatpak people get onto Rust through their software
  centre or `flatpak update`, once.
- **AppImage:** packed with the pinned `appimagetool` and runtime `main`
  uses.

### What gets published

| Where | What |
|---|---|
| GitHub Release `v0.2.0` | `Loaf-Chat-0.2.0.dmg`, `Loaf-Chat-0.2.0-x86_64.AppImage` |
| `get.loaf.moe/appcast.xml` | One feed, signed with the Sparkle key: the DMG for macOS, marked `sparkle:hardwareRequirements` `arm64`, and the AppImage marked `sparkle:os="linux"`, which Sparkle skips |
| `get.loaf.moe/latest.json` | For Dart AppImage installs only: the version, the build and the Rust AppImage, signed the way the Dart app checks |
| `get.loaf.moe/repo/`, `loaf-chat.flatpakref`, the download page, `CNAME` | As today, without the Windows link |

Order, as on `main`: assets to a draft Release, the Release made public, then
gh-pages. A feed never names a file that is not there.

### Secrets the workflow reads

`MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`, `NOTARY_KEY_P8`,
`NOTARY_KEY_ID`, `NOTARY_ISSUER_ID`, `SPARKLE_PRIVATE_KEY`,
`FLATPAK_GPG_PRIVATE_KEY`: the set Chris approved.

And `APPIMAGE_PRIVATE_KEY` *(approved by Chris: nobody is stranded)*. Dart
AppImage installs only accept a `latest.json` signed with it, so reading it
is what moves them onto Rust. Rust's own AppImage updates never use it.

Each script takes a secret from the environment, unsets it before anything
downloaded runs, and deletes any file it wrote it to, as `main`'s do.

## Failures

| Situation | What happens |
|---|---|
| The feed or the download cannot be reached, or the server errors | Logged; nothing shown; the next check tries again |
| A download is cut off | The engine resumes it; Sparkle retries at its next check |
| A signature or hash does not match | The file is discarded; the banner says so |
| A Flatpak install fails | The banner says so; the portal's next signal tries again |
| The AppImage's folder is not writable | The banner says so; nothing is downloaded |
| The Flatpak portal is missing or older than version 2 | No updater. The software centre updates the app |
| The portal refuses a release with a new permission | The `flatpak update` popover |
| Restart is asked for and the install fails | The old build keeps running; the banner shows |
| The feed offers the same build or an older one | Ignored |
| A release job fails | Nothing is published: the feeds move last |
| A bad release | Publish a higher version |

## Testing

- **The Flatpak driver**, against the fake portal: already installed by the
  system; remote newer and installed; refused for a new permission; a failed
  install; a portal below version 2; the feed unreadable.
- **The status mapping:** each backend's statuses into the five rows; which
  failures are silent and which show which banner, once per version.
- **Which backend:** one test per row of that table.
- **The AppImage backend's configuration**, against a local HTTP server and a
  feed signed with a test key: a good update replaces the file; a bad
  signature leaves it.
- **The shell:** the button and popover in each state, the banner, and
  restart leaving the call first.
- **By hand on the Mac before the PR:** two ad hoc signed bundles with
  Sparkle embedded and a feed on localhost; the older one downloads, shows
  the popover and restarts into the newer. Screenshots of each state.
- **On Chris's Linux machine:** the AppImage against a local feed; the
  Flatpak driver against the real portal.

### Cannot be verified before the first tag

- Developer ID signing and notarisation of the Rust bundle in CI.
- Whether the Dart app's Sparkle (2.8.0) honours the `arm64` mark. If it
  does not, an Intel Mac on the Dart app installs a build it cannot launch.
  Apple silicon only was decided knowing Intel Macs are left behind.
- That a Dart copy's Sparkle accepts the Rust DMG. The signing team and the
  Sparkle key match, but the bundle id changes from `moe.loaf.chat.ios` to
  `moe.loaf.chat`.
- That the Dart AppImage updater swaps in the Rust AppImage.
- Whether the Flatpak portal shows a permission dialog the first time
  `Update()` is called.

The first tag is the test, as releases are tested here. If the macOS handover
fails, Dart Macs stay on Dart and the fix is a second tag.

## Left to the builder

- How the app folder gathers its libraries on each platform.
- The shape of the portal trait and the feature's state enum.
- Where in the title bar row the button sits at each window width, following
  the wire.
