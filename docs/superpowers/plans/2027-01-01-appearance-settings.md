# Appearance settings Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Settings gains an appearance section that chooses the mode (light, dark, system), shows the theme, and chooses the motion (full, reduced, system), kept in `settings.json`.

**Architecture:** The core holds the chosen mode and motion behind a `SettingsStore` port and publishes them with the failure that holds, if any. The desktop keeps them in `settings.json` in the data folder, wears them in one place (`Root::wear_settings`), and draws the section with `ui/` components, the Theme picker among them.

**Tech Stack:** Rust, GPUI, gpui-component, eyeball, serde_json, tempfile, ashpd (Linux).

**Spec:** `docs/superpowers/specs/2027-01-01-appearance-settings-design.md`, the wires canvas (Settings page, `SettingsAppearance*.dc.html`), the design system's `components/ThemePicker`.

## Global Constraints

- Features draw with `ui/` components only.
- No emoji in Loaf's copy; labels lowercase, sentences capitalised with a full stop.
- On-screen errors are one line: what failed and the real cause.
- No test asserts a label or constant against its own literal.
- No compile-time `x11` / `wayland` / `portal` features; a missing portal is told at run time with `platform::portal::is_missing`.
- Workspace lints: no float arithmetic, `as` casts, unwrap/expect/panic outside tests.

## Review Focus

- `settings.json` holds JSON that parses but names a value this version doesn't know (`"mode": "sepia"`): the read fails with the parser's cause, and the choices start as system.
- `settings.json` is unreadable at start and a choice is then made: the file is replaced whole and the failure clears.
- The data folder is read-only: every change applies in the window and the banner names the cause until a save works.
- Two choices made in quick succession: the file ends holding both.
- No settings portal (Xorg): motion `system` is full motion and mode `system` is what the window reports.

---

### Task 1: The core holds the choices

**Files:**
- Create: `crates/loaf-core/src/settings.rs`, `crates/loaf-core/src/ports/settings_store.rs`, `crates/loaf-core/tests/integration/settings.rs`
- Modify: `crates/loaf-core/src/{lib.rs,ports.rs,core.rs,fakes.rs}`, `crates/loaf-core/tests/integration/{main.rs,support.rs}`

**Interfaces (produces):**
- `settings::{Mode::{Light, Dark, System}, Motion::{Full, Reduced, System}}`, both `Default` = `System`.
- `settings::AppSettings { pub mode: Mode, pub motion: Motion }`.
- `settings::SettingsState { pub chosen: AppSettings, pub failure: Option<SettingsFailure> }`, `SettingsFailure::{Read(SettingsReadError), Write(SettingsWriteError)}`.
- `Settings::state(&self) -> SettingsStates` (`get()`, `async next()`), `async set_mode(&self, Mode)`, `async set_motion(&self, Motion)`.
- `ports::settings_store::SettingsStore { async read() -> Result<Option<AppSettings>, SettingsReadError>; async write(AppSettings) -> Result<(), SettingsWriteError> }`; both errors are `{ pub cause: String }`.
- `Platform.settings: Arc<dyn SettingsStore>`, `Core::settings() -> &Arc<Settings>`, `fakes::FakeSettingsStore` (`fail_next_read_with`, `fail_next_write_with`).

Tests (integration, `TestDevice`): nothing kept starts as system with no failure; kept settings are read at launch; a chosen mode is published and kept; a chosen motion leaves the mode; a choice the store won't save still applies and publishes `Write`; the next saved choice clears a `Write` and a `Read` failure; unreadable settings start as system and publish `Read`; a subscriber gets each change.

### Task 2: `settings.json`

**Files:**
- Create: `crates/loaf-desktop/src/platform/settings_store.rs`
- Modify: `crates/loaf-desktop/src/platform.rs` (`ports(data_dir)`), `crates/loaf-desktop/src/startup.rs`

`SettingsFile::new(data_dir: &Path)`. Reads `settings.json`; no file is `None`. Writes a temp file beside it and renames it over. Causes are the `io::Error`'s or `serde_json::Error`'s own text. File shape: `{"mode": "light|dark|system", "motion": "full|reduced|system"}`, both optional, unknown fields skipped.

Tests (unit, temp dir): no file reads as none; what is written is read back; a file that isn't JSON fails with the parser's cause; an unknown value fails; a folder that can't be written fails with the system's cause and leaves the old file; an unknown field is skipped.

### Task 3: The window wears the choices

**Files:**
- Create: `crates/loaf-desktop/src/platform/reduced_motion.rs` (takes over from `ui/motion/reduced.rs`)
- Modify: `crates/loaf-desktop/src/{lib.rs,startup.rs,bridge.rs,app.rs,platform.rs}`

`Root::wear_settings(window, cx)` reads the chosen settings the root observes (system when the core didn't start) and applies `Theme::apply` (light, dark, or `window.appearance()`) and `cx.set_reduce_motion` (off, on, or the system's). It runs when the window opens, when the window's appearance changes, when the window becomes active, and when the settings change (`Bridge::observe_settings`). On Linux the system's reduced motion is read through the settings portal; when `is_missing`, motion is full.

Tests (desktop integration, fake store): a kept dark mode opens the window dark; choosing light on a dark window turns it light; motion reduced sets `cx.reduce_motion()`; motion full clears it.

### Task 4: Theme picker

**Files:**
- Create: `crates/loaf-desktop/src/ui/theme_picker.rs`
- Modify: `crates/loaf-desktop/src/ui.rs`, `docs/superpowers/specs/2026-12-12-desktop-design-system-design.md`

`ThemePicker::new(id, themes, chosen: &Theme, faces: ThemeFaces)`, `ThemeFaces::{Light, Dark, Both}`; one tile per theme given (matcha), 132 wide, picture 76 tall, `radius-md`, 1px `border` ring; chosen: 2px `ink` ring 2px off the picture, name `ink` 600. Faces are drawn from the theme's own `Scheme`s.

### Task 5: The appearance section and its shell

The shell: the title bar's gear and the settings shortcut open a `SettingsDialog` the `Shell` owns, so it is there once signed in and synced; its section list holds "appearance".

**Files:**
- Create: `crates/loaf-desktop/src/ui/dialog.rs`, `crates/loaf-desktop/src/features/settings.rs`, `crates/loaf-desktop/src/features/settings/appearance.rs`
- Modify: `crates/loaf-desktop/src/{features.rs,messages.rs,app.rs,startup.rs,lib.rs}`, `crates/loaf-desktop/src/features/shell.rs`, `crates/loaf-desktop/src/ui/{theme.rs,icon.rs,window_chrome.rs}`, `crates/loaf-desktop/design/tokens.json` (the `scrim` token), `crates/loaf-desktop/tests/integration/{settings.rs,support.rs}`

`ui::dialog::Dialog` is the design system's Dialog on gpui-base's `Dialog`: the scrim from under the title bar, the ground, the arrival, Escape and a press on the scrim, the focus in and back.

Section, top to bottom: Danger Banner while a failure holds ("couldn't read settings.json" / "couldn't save settings.json", body the cause as a sentence); "mode" with "System follows your desktop." and Segmented light / dark / system; "theme" with the Theme picker; "motion" with "Reduced shows changes at once, without movement." and Segmented full / reduced / system.

Tests (desktop integration): the section shows the kept choices; choosing dark publishes and keeps it; a read failure shows its banner; a save failure shows its banner and the choice stays; the next save clears the banner; Settings opens from the gear and the shortcut and closes on Escape; no gear before sign-in or during first sync.

### Task 6: Specs, gate, Linux, screenshots

Write the spec; `mise run check`; build and test on `chris-pc`; screenshot the section in light and dark against the boards.
