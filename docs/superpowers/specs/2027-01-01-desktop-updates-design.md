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
| Settings › updates | The release the build is, "check now", and the update or failure the title bar and toast show, in Settings (`2027-01-01-appearance-settings-design.md`) |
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
| A failure the person should know of | No change to the button | A danger Banner above the profile card (see "Failures are quiet") |

- **Flatpak reading of the wires.** When the portal installs the update,
  Flatpak shows the same "is ready / restart to update" popover as every other
  build. The "use `flatpak update`" popover is what shows when the portal
  refuses (a release that adds a permission). *(Confirmed by Chris.)*
- **macOS has no percentage.** Sparkle does not report download progress,
  so on macOS the downloading popover shows an indeterminate progress bar.
  *(Decided by Chris.)* The design system's Progress has the indeterminate
  form (a fill a third of the track wide that crosses it once every
  `duration-proof`, holding in the middle under reduced motion), and the
  UpdateDownloadingMac boards draw this state.
- **Restart leaves the call first**, the way quitting does, then installs and
  relaunches. *(My call.)*
- **A download of unknown size** shows "downloading" with no percentage over
  the indeterminate bar, on every backend: macOS throughout, and Linux
  until the first progress arrives and while the update installs.
- **Where the button sits.** It is the chrome's trailing control
  (`WindowChrome::trailing`), shown on the signed-in shell only. On Linux it
  sits in the title bar before a 1px divider and the window buttons, as the
  wire draws it; where the desktop draws no buttons at the right, and on
  macOS, it sits `space-2` from the trailing edge. There is no Mac wire for
  it. *(My call; Chris to confirm from a screenshot.)*
- **`flatpak update` is inline code** (`ui/code.rs`), built to the design
  system's Code spec. "Selects in full on the first click" is not built:
  the text selection gpui-component ships has no way to do it.

### Failures are quiet

Chris: be quiet about it; people can be offline and the offline banner
already says so. A network failure and a download that fails its signature
are different things and are not treated alike.

- **Silent, logged, retried at the next check:** the feed or the download
  cannot be reached, or the server answers with an error. The drawn "The
  update server had a problem" banner is not built.
- **A danger Banner in the toast stack above the profile card**, where the
  wire draws it and where the shell's other banners show, for the rest.
  It stays until it is dismissed, or until the update is in place (staged,
  or the app is up to date), so an hourly re-check does not pop it again;
  once dismissed it does not return for that version. *(Split and copy
  approved by Chris.)*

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
- **The AppImage is verified by its signature** (`Verification::Signature`):
  the appcast carries an Ed25519 signature for each download and no separate
  hash, which the engine's strict mode would also ask for.
- **One copy at a time, across an update.** Under Flatpak the single-instance
  socket lives in `$XDG_RUNTIME_DIR/app/moe.loaf.chat/`, the one runtime
  folder the sandbox shares between the old copy and the new. The copy the
  portal starts after an update (`LOAF_RELAUNCHED=1`) waits up to 10 seconds
  for the old one to quit.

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
  - `remote-commit` differs from `local-commit`: report found and, at
    once, downloading with no size yet, so the wait for the portal's first
    progress does not read as "use `flatpak update`". Call `Update()` and
    follow `Progress` (running: downloading with the portal's percentage;
    done: ready; failed: failed; ended with nothing to install: up to
    date).
  - `Update()` refused: stay at "available", which the UI draws as the
    `flatpak update` popover, with no failure shown. The portal's errors
    that count as refused are `org.freedesktop.DBus.Error.NotSupported`
    (the release asks for a new permission, or the desktop has no Access
    portal), `AccessDenied` (the person said no to Flatpak's "Update loaf?"
    dialog) and `ServiceUnknown` (the desktop service Flatpak asked to draw
    that dialog can't, as on a desktop Flatpak doesn't know that has the
    GNOME portal backend installed). *(Decided by Chris: a desktop that
    can't ask is configuration, not an error.)*
- `relaunch`: the portal's `Spawn` with the latest-version flag, then quit.
- `check`: nothing. The portal keeps its own schedule.
- **The version** comes from the feed, because the portal speaks in commits.
  If the feed cannot be read the update still installs with no notice. The
  version is read again only when the portal next signals, which may not
  happen in that run: the update is then simply there at the next launch.
  *(My call: no versionless copy, and no timer of ours to read it again.)*
- The driver talks to the portal through a small trait so tests can stand in
  a fake: there is no session bus on the Mac or in CI.

### UI

- `features/shell`: an update button in the window chrome and its popover,
  drawn with `ui/` components only (`IconButton`, `Popover`, `Progress`,
  `Button`, `Banner`, `CodeSentence`). The button's icon follows its
  state, as the wires draw it: Lucide `download` while an update downloads
  or waits on Flatpak, and `rotate-cw`, the restart, once one is in place.
  `download` is also the icon of Settings › updates.
- The app's `Updates` global follows the updater and holds what the UI
  reads: the notice, the failure to show, and which version's banner was
  dismissed. The UI observes the global only.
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
- **The build number is 1000 plus the commit count on `rust`.** It is the
  bundle's `CFBundleVersion` and the feed's `sparkle:version`; the version
  name is shown to people. Sparkle and
  the Dart AppImage updater compare build numbers, the last Dart build is 550
  and `rust` (an unrelated history of squash merges) counts far fewer. The offset keeps every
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
`latest.json` and signs both (`loaf-release feeds`). The same binary embeds,
configures, signs and checks Sparkle in the bundle (`embed-sparkle`,
`verify-sparkle`) through that library, which is already in `Cargo.lock`:
a `cargo:` tool in `mise.toml` would be compiled by every CI run.

### Jobs

| Job | Runner | Does |
|---|---|---|
| `version` | `ubuntu-latest` | Checks the tag; prints the version name and build number |
| `macos` | `macos-latest` (Apple silicon) | Release build; bundle; embed and sign Sparkle; sign the app with Developer ID and the hardened runtime; DMG; notarise and staple |
| `linux` | `ubuntu-24.04` | Release build; one app folder (`bin/`, `lib/`, `share/`) with the binary and the libraries a desktop lacks; the AppImage from that folder. Reads no secret |
| `flatpak` | `ubuntu-latest`, Flatpak container | Commits the same app folder to the signed Flatpak repo, on top of what gh-pages holds |
| `publish` | `ubuntu-latest` | Only if all passed: writes and signs both feeds (the only job that reads `SPARKLE_PRIVATE_KEY` and `APPIMAGE_PRIVATE_KEY`), the GitHub Release, then gh-pages |

- **The macOS runner** is used by this workflow only, on tags. `ci.yml` is
  untouched: tests only, one Linux runner.
- **A cold release build** takes 20 to 40 minutes per platform; nothing is
  cached between tags.
- **The bundle carries every library that is not the system's.** On macOS
  that is libvpx and dav1d from Homebrew, copied into `Contents/Frameworks`
  and signed; the bundle's `LSMinimumSystemVersion` is the newest macOS any
  of its code was built for, which is the runner's. The appcast's macOS
  item carries the same version as `sparkle:minimumSystemVersion`, so
  Sparkle leaves a Mac on an older macOS on the build it has. On Linux both codecs are
  linked statically, and the binary looks in `$ORIGIN/../lib` for anything a
  later build adds.
- **The AppImage needs glibc 2.39** (Ubuntu 24.04, Fedora 40, current Arch),
  because the build needs libraries Ubuntu 22.04 does not have. *(My call.)*

### macOS

- `Info.plist` is stamped with the version and build, and
  `loaf-release embed-sparkle` writes `SUFeedURL`, `SUPublicEDKey`,
  `SUEnableAutomaticChecks`, `SUAllowsAutomaticUpdates`,
  `SUAutomaticallyUpdate` and `SUScheduledCheckInterval` and copies the
  pinned, checksummed `Sparkle.framework` (2.10.0) in.
- Signed inside out: Sparkle's helpers and framework, the bundled
  libraries, then the app with `--options runtime` and the entitlements
  file. No provisioning profile.
- `loaf-release verify-sparkle` (which runs `codesign --verify --deep
  --strict`) gates the DMG; the gates also check the version, the build,
  Developer ID, the hardened runtime, the two entitlements, and that no
  code in the bundle links outside it.
- `APPLE_SIGNING_IDENTITY=-` makes an ad hoc signed bundle and an unsigned
  DMG with no secret, for trying the updater on one Mac.
- The DMG is signed, notarised with the App Store Connect key, and stapled.

### Linux

- **Flatpak** (`moe.loaf.chat`, branch `stable`, the same remote): packages
  the folder CI built, on `org.freedesktop.Platform` 26.08. Its permissions are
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
| `get.loaf.moe/appcast.xml` | One feed, signed with the Sparkle key: the DMG for macOS, marked `sparkle:hardwareRequirements` `arm64` and `sparkle:minimumSystemVersion`, and the AppImage marked `sparkle:os="linux"`, which Sparkle skips |
| `get.loaf.moe/latest.json` | For Dart AppImage installs only: the version, the build and the Rust AppImage, signed the way the Dart app checks |
| `get.loaf.moe/repo/`, `loaf-chat.flatpakref`, the download page, `CNAME` | As today, except the page's look and copy: it is drawn with the Loaf design system (`tokens.css` and `bundle.css` are copies of it, published beside the page), follows the system theme, has the loaf.chat lockup above the heading "fresh out of the *oven*" (Chris's words, the page's one loaf joke). The page's Windows link points at the last Dart build (0.1.33) until the Rust app has a Windows build |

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
downloaded runs, and deletes any file it wrote it to, as `main`'s do. On
macOS both cargo builds run before the certificate reaches a keychain or
the notary key a file. The Flatpak key is imported into a keyring of the
script's own that is deleted when it ends, and the step that installs
packages and clones gh-pages runs without it.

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
| Under Flatpak the restart fails | The update is already installed: the banner reads "couldn't restart into loaf 0.2.1", "Quit and reopen loaf to get the update." *(Chris: show that loaf needs a restart.)* |
| The feed offers the same build or an older one | Ignored |
| A release job fails | Nothing is published: the feeds move last |
| A tag that is already published is run again | `publish` refuses: its files are what installed apps are downloading |
| "restart to update" is pressed twice | The second press does nothing |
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

## Settled while building

What was left to the builder (how the app folder gathers its libraries, the
shape of the portal trait and the state enum, where the button sits) is
written into the sections above. What was and was not checked by hand is in
`desktop-updates-findings.md`.
