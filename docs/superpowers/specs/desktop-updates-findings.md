# Desktop updates: what was checked, and what is owed

Companion to `2027-01-01-desktop-updates-design.md`. Written 2027-01-01,
before the first Rust tag.

## Checked by tests

| What | Where it runs |
|---|---|
| Which build updates how; the release stamp | macOS and Linux unit tests |
| The status mapping, and which failures show which banner | macOS and Linux unit tests |
| The Flatpak driver against a fake portal: already installed, installed by the app, refused, failed, feed unreadable | macOS and Linux unit tests |
| The AppImage backend against a local server and a feed signed with a test key: a good update replaces the file, a bad signature leaves it, the hourly check | Linux unit tests (Docker, Ubuntu 24.04, arm64) |
| The single-instance socket under Flatpak, and the relaunched copy waiting for the old one | Linux unit tests |
| The title bar button, the popover in each state, the failure banner (sticky, dismissed once per version), restart leaving a call first | macOS and Linux integration tests, against a scripted driver |
| The chrome's trailing control takes clicks, with and without a title bar | Linux unit tests |
| The feeds: the appcast names the oldest macOS the build runs on, verifies the way the Linux updater checks it, `latest.json` verifies with the checked-in AppImage key, a key that is not the published one is refused | `loaf-release` unit tests |

## Checked by hand on the Mac

Run 2027-01-01 on macOS 27 with two ad hoc builds from `tool/release/macos.sh`
(0.2.0 build 1001, 0.2.1 build 1002), the first pointed at a feed served on
this Mac and signed with a throwaway key.

| What | Result |
|---|---|
| 0.2.0 starts with a newer release in the feed | Sparkle read the feed and downloaded the disk image with no window of its own; the app showed the accent update button at the title bar's trailing end |
| The popover | "loaf 0.2.1 is ready" and "restart to update" |
| "restart to update" | The app quit and came back as 0.2.1, build 1002, in the same place, signed in |
| A feed item with `sparkle:minimumSystemVersion` 26.0 and `arm64` | Offered on this Mac (macOS 27, Apple silicon) |
| A feed whose signature is for other bytes | The "couldn't verify loaf 0.2.1" banner above the profile card; no button; the app stayed 0.2.0 |

Not seen: the downloading state (the download finished before the window
opened), the light theme, a call being left before the restart (tests cover
it), and a Mac older than the minimum being left alone.

An ad hoc build makes macOS ask for the keychain at each launch, because its
signature changes with every build. A Developer ID build does not.

## Checked by running the scripts here

| What | Result |
|---|---|
| `release:version` on throwaway local tags | `name=` and `build=` (1000 + the count) printed; a tag off `rust` and a tag not shaped `vN.N.N` are refused |
| `tool/release/macos.sh` with `APPLE_SIGNING_IDENTITY=-` | A bundle with Sparkle 2.10.0, libvpx and dav1d inside, no link outside the bundle, `verify-sparkle` and `codesign --verify --deep --strict` passing, version and build stamped, a DMG |
| `release:site` | The page lays out with the version, both links and the fonts |
| `tool/release/linux.sh` in the Ubuntu 24.04 image (arm64) | The release build links; the app folder is `bin/loaf-desktop` (runpath `$ORIGIN/../lib`), an empty `lib/`, the desktop entry, icons and metainfo; `bundle.tar` is written; both pinned downloads match their checksums. It stops at appimagetool, which is x86_64. The binary is 217 MB |
| `release.yml` | Parses as YAML. It has never run |

## Not checked: only the first tag can

- Developer ID signing, the hardened runtime with the real certificate,
  notarization and stapling of the Rust bundle.
- The macOS runner's release build. The app has only ever been built on one
  Mac; the runner needs `macos-deps` and whatever else that Mac already had.
- The AppImage being packed (appimagetool is x86_64; the image here is
  arm64) and starting on an x86_64 desktop.
- The Flatpak build in the `freedesktop-26.08` container, the signed commit,
  and the repo landing on top of the Dart builds in gh-pages.
- `publish.sh`: the GitHub Release, and gh-pages.
- The Dart app's handover on each platform (see the design doc).

## Owed on Chris's Linux machine

1. **AppImage against a local feed.** Build two AppImages (0.2.0, 0.2.1),
   serve an appcast signed with a test key, run 0.2.0 from a writable
   folder: the button appears with a percentage, "restart to update" swaps
   the file and starts 0.2.1. Then from a read-only folder: the "couldn't
   download" banner.
2. **Flatpak, the real portal.** Install 0.2.0 from a local repo, commit
   0.2.1 to it:
   - does the first `Update()` show a permission dialog;
   - does progress arrive, and does the popover's percentage follow it;
   - does "restart to update" start the new build, and does it wait for the
     old copy (the 10 second single-instance wait);
   - a release that adds a permission: is the refusal reported under the
     names the driver reads (`NotSupported`, `AccessDenied`), giving the
     `flatpak update` popover;
   - the monitor's first signal: is an update that was already pending at
     launch reported, or only ones that arrive later.
3. **A call joined from inside the Flatpak.** A call's sound goes through
   PipeWire, which the manifest's `--filesystem=xdg-run/pipewire-0` lets in.
   Nobody has joined a call from the sandboxed build.
4. **The title bar button on Linux**, on a desktop with buttons at the right
   (GNOME, KDE), one with none, and a tiler with no title bar.

## Limits worth knowing

- **The Mac build needs the runner's macOS or newer.** Homebrew's libvpx and
  dav1d are built for the macOS they are installed on, and the bundle's
  `LSMinimumSystemVersion` says so. Built on this Mac the bundle needs
  macOS 26.0. Lowering it means building both codecs from source with a
  lower deployment target.
- **A Flatpak update whose version could not be read gets no notice** in
  that run unless the portal signals again. It is there at the next launch.
- **A failed relaunch under Flatpak reads "Flatpak reported an error
  installing it"**, though the update is installed and the next launch runs
  it. Its own line needs copy.
- **Inline code does not select in full on the first click**, as the design
  system's Code spec asks: gpui-component's text selection has no way to do
  it.
- **A download of unknown size shows no bar** until Progress has an
  indeterminate state (asked of the design system session 2027-01-01, not
  yet answered). That is every download on macOS.
