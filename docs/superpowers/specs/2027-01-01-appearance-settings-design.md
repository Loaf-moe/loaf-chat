# Appearance settings

Status: built to Chris's rulings on PR 53 (`claude/linux-xorg`) and the
approved wires (Loaf wires canvas: Settings › appearance, its mode, motion
and failure boards). Card:
https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10651326376

## Why

The window wore the system's light or dark and the system's reduced
motion, with no way to choose. On a desktop with no settings portal (Xorg
without `xdg-desktop-portal`) there is no system answer to follow, so the
app needs its own choice.

## Goals

- A person chooses light, dark or system, and full motion, reduced motion
  or system. Each choice applies at once and is kept for the next launch.
- A choice that can't be kept still applies, and the failure is named with
  its cause where the choice was made.
- Where no portal answers, system is light and full motion.

## Not in this change

- More themes than matcha. The Theme picker shows the one theme, chosen;
  it has no choosing until there is a second.
- Settings › updates, and the profile header the wires draw over the list
  of sections (name, user id, "Edit your profile").
- Display servers or portals as build features: what the desktop offers is
  found out at run time.

## Design

### Core

`loaf_core::settings` holds the stored choices as plain values:

- `Mode`: `Light`, `Dark`, `System` (default).
- `Motion`: `Full`, `Reduced`, `System` (default).
- `AppSettings { mode, motion }`.
- `SettingsState { chosen: AppSettings, failure: Option<SettingsFailure> }`,
  published by `Settings::state()`.
- `SettingsFailure::Read(SettingsReadError)`: the kept settings couldn't be
  read at start, and every setting follows the system.
  `SettingsFailure::Write(SettingsWriteError)`: the last choice is in use
  and wasn't kept. Both errors carry the cause whole, as text.
- `Settings::set_mode` and `Settings::set_motion` publish the choice at
  once, then write all the settings. A write that works clears the
  failure, a read failure included; one that fails publishes `Write` and
  leaves the choice in use. Choices are written one at a time, in the
  order made.

The port is `SettingsStore`: `read() -> Result<Option<AppSettings>,
SettingsReadError>` (`None` when nothing was kept) and `write(AppSettings)
-> Result<(), SettingsWriteError>`. `Core::settings()` is there from
start, signed in or not.

### Desktop: the file

`platform::settings_store::SettingsFile` keeps the settings in
`settings.json` in the data folder:

```json
{ "mode": "dark", "motion": "system" }
```

- No file reads as nothing kept. A setting the file leaves out is system.
  A field this version doesn't know is skipped.
- A file that isn't JSON, or holds a value this version doesn't know,
  fails the read with the parser's text as the cause.
- A write goes to `settings.json.new`, which is then renamed over the
  file, so a failed write leaves the old file whole. The cause is the
  system's error text ("Permission denied (os error 13)").

### Desktop: the window wears the choices

`Root::wear_settings` applies the chosen settings: the theme's light or
dark scheme, or for system the one for `window.appearance()`; and
`cx.set_reduce_motion` off, on, or for system what
`platform::reduced_motion::system_reduces_motion` reads. It runs when the
window opens, when the settings change, when the window's appearance
changes, and when the window becomes active (the system's reduced motion
is changed in the system's settings, away from the window).

The system's reduced motion is `NSWorkspace`'s
`accessibilityDisplayShouldReduceMotion` on macOS and the settings
portal's `reduced_motion` on Linux. Where `platform::portal::is_missing`
says no portal answers, motion is full; GPUI reports such a window as
light.

### Desktop: Settings

Settings is a dialog over the signed-in app (`features::settings`), 720 by
540 where the window has the room, under a scrim that starts below the
title bar.

- **Opening.** The title bar's gear (an `icon-sm` icon button labelled
  "Settings", active while Settings is open) and the settings shortcut, ⌘,
  on macOS and Ctrl+, elsewhere. Both are there once the shell is: the
  sign-in and first-sync pages have neither.
- **Closing.** Escape, the "Close settings" button in the section's
  header, a press on the scrim, or the gear again. The focus goes back to
  what had it.
- **Sections.** A list down the leading side, 248 wide on `bg`; it holds
  "appearance".
- **Appearance**, top to bottom, `space-6` apart:
  - A danger Banner while a failure holds: "couldn't read settings.json"
    or "couldn't save settings.json", over the cause as a sentence
    ("Permission denied (os error 13).").
  - "mode", "System follows your desktop.", and a Segmented of light,
    dark, system.
  - "theme" and the Theme picker: matcha, pictured in its light face in
    mode light, its dark face in mode dark, and both in mode system.
  - "motion", "Reduced shows changes at once, without movement.", and a
    Segmented of full, reduced, system.

The section draws with `ui/` components only: `Dialog`, `ListRow`,
`IconButton`, `Banner`, `Segmented`, `ThemePicker`, `Text`.

## Tests

- Core, on the fake store: the kept settings are the ones in use at
  start; a choice is published before it is written and kept after; a
  failed read starts from system with the failure; a failed write keeps
  the choice in use with the failure; the next write that works clears
  either failure; two choices end with both kept.
- The file, in a temp folder: no file; what is written is read back;
  not JSON; an unknown value; an unknown field; a setting left out; a
  folder that can't be written keeps the old file; a missing folder.
- The desktop, on the fake store: a kept dark mode opens the window dark;
  a chosen mode and motion change the window at once; the gear, the
  shortcut, Escape, the close button and the gear again; no way into
  Settings from sign-in or the first sync; the section shows the kept
  choices, and system with nothing kept; a choice is worn and kept; a
  read failure and a save failure are each named with their cause, the
  choice staying in use; the next save that works takes the banner away;
  the banner is still there when Settings opens again.
- `ui::dialog`: Escape and a press on the scrim ask to close; a press on
  the ground or above the scrim doesn't; the focus goes back.
- `ui::theme_picker`: each face, the chosen ring, the name.
