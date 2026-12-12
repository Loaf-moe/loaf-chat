# Desktop polish: plan

Spec: `../specs/2026-12-08-desktop-polish-design.md`. Branch
`feat/desktop-polish`, off `feat/desktop-linux`. Each task ends with
`mise run check` green and a commit.

## 1. Bundle and icon

- `crates/loaf-desktop/macos/AppIcon.icns`: `iconutil` over the Dart app's
  `macos/Runner/Assets.xcassets/AppIcon.appiconset` (from `main`), committed.
- `crates/loaf-desktop/macos/Info.plist`, as the spec lists.
- `mise.toml`: `bundle` builds the binary, lays out
  `target/debug/Loaf Chat.app` and signs it ad hoc; `desktop` depends on it
  and runs `open`.
- Check: the app opens from the bundle with the icon in the Dock; a stored
  session still restores, or note what the keychain asked.

## 2. Single instance

- `startup.rs`: `cx.on_reopen` activates the app and its window. The
  handler is a function a test can call.
- Test: after the handler runs, the window is the active one.
- Check: `open` on the running bundle, and on a minimised one, brings the
  window forward and starts no second process.

## 3. Window chrome

- `startup.rs`: `appears_transparent`, traffic lights at (16, 16), macOS
  only.
- `ui/drag_band.rs`: the 44 px band. Press then move starts the window
  move; double-click calls `titlebar_double_click`.
- `app.rs`: `Root` lays the band over its content on macOS.
- Tests: the band has bounds on the sign-in page and on the failure face.
- Check: screenshot light and dark; drag, double-click, fullscreen.
