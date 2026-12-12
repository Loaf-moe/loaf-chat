# Desktop polish: bundle, icon, single instance, window chrome

Three things the desktop app needs on **macOS** before more features land on
it. Linux gets its own chrome, icon and single instance as a follow-on, built
and checked on a Linux machine.

## Why

`mise run desktop` runs a bare binary. Launched twice it opens twice, the
Dock shows a generic icon, and the window sits under the stock title bar.

## Goals

- The app is a `.app` bundle with the Loaf Chat icon.
- Launching it while it runs brings its window forward.
- The window has no title bar of its own drawing; Loaf's screens run to the
  top edge under the real traffic lights.

## Non-goals

| | Where it goes |
|---|---|
| Linux chrome, icon, single instance | A follow-on to the Linux desktop PR |
| Developer ID signing, notarising, a DMG | Releases |
| Controls folded into channel columns | The room list, when columns exist |

## Anti-goals

- A bar across the top of the window. No height goes to chrome.
- Controls Loaf draws in place of the system's. The traffic lights are
  Apple's, with their hover glyphs, the green-button menu and inactive
  dimming.

## Approaches

**Bundle or bare binary.** A bare binary needs a runtime Dock icon and a
socket in the data folder to find a running copy. A bundle gets both from
macOS: the `.icns` shows everywhere, and LaunchServices refocuses a running
app. Chris chose the bundle, with the id `moe.loaf.chat`.

**Traffic lights.** The Dart app hid the system buttons and drew three dots
in Loaf's palette, reimplementing hover, key-window state and double-click.
GPUI's transparent title bar keeps the real ones. Chris chose the real ones.

**Drag area.** gpui-component's `TitleBar` is a bordered 34 px strip. Loaf
uses an unpainted band over its own screens, so nothing is added to look at.

## Design

### Bundle and icon

`mise run bundle` builds `loaf-desktop` and assembles
`target/debug/Loaf Chat.app`:

```
Loaf Chat.app/Contents/
├─ Info.plist                 crates/loaf-desktop/macos/Info.plist
├─ MacOS/loaf-desktop         the debug binary
└─ Resources/AppIcon.icns     crates/loaf-desktop/macos/AppIcon.icns
```

then signs it ad hoc (`codesign --force --sign -`), which seals the plist to
the binary. `mise run desktop` depends on `bundle` and opens the app with
`open`. `AppIcon.icns` is made once with `iconutil` from the Dart app's
macOS icon set and committed.

`Info.plist` holds `CFBundleIdentifier` `moe.loaf.chat`, the name
"Loaf Chat", `CFBundleIconFile`, `NSHighResolutionCapable`,
`LSMultipleInstancesProhibited`, and the version as `0.1.0`.

One-time cost: the keychain items were made by the bare binary, so macOS may
ask to allow the bundle, or the session may need signing in again. While the
Dart Loaf Chat is installed, macOS treats the two as one app.

### Single instance

`LSMultipleInstancesProhibited` makes Finder, the Dock and `open` hand a
second launch to the running app. The app handles that reopen event
(`App::on_reopen`) by activating itself and its window, which also brings a
minimised window back. Running `Contents/MacOS/loaf-desktop` by hand can
still start a second copy.

### Window chrome

The window opens with `appears_transparent` and the traffic lights at
(16, 16). The title stays "Loaf Chat" for Mission Control and the Window
menu; macOS doesn't draw it.

`Root` lays an unpainted band 44 px tall across the top of whatever it
shows, the "couldn't start" face included. Pressing and dragging in the band
moves the window (`Window::start_window_move`, AppKit's own drag);
double-clicking does what System Settings says (`Window::titlebar_double_click`).
The band sits above the page, so the top 44 px of a page holds nothing to
click. The sign-in panel's content is bottom-aligned and the form is
centred, so nothing moves.

Fullscreen and inactive windows are left to macOS.

On Linux the window keeps its server title bar and `Root` adds no band.

## Tests

- The band is there on the sign-in page and on the failure face (macOS).
- The reopen handler activates the window.
- The bundle, icon, refocus and the look are checked by running the app.
