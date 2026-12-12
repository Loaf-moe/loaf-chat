# Desktop polish on Linux: plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans
> to implement this plan task by task.

**Goal:** the Linux app gets its icon, a single instance, and Loaf's own
chrome where the desktop draws title bars.

**Architecture:** a desktop entry matched by app id; a Unix socket claimed
before gpui starts; gpui-component's `TitleBar`, wrapped as `WindowChrome`
and themed through Loaf's registered `ThemeConfig`s, shown where the
compositor and desktop call for it.

**Spec:** `../specs/2026-12-08-desktop-polish-linux-design.md`. Branch
`feat/desktop-polish-linux`, off `feat/desktop-polish` (#32).

## Global constraints

- App id `moe.loaf.chat`; title "Loaf Chat"; band 44 px.
- No new crates in `Cargo.lock`. `gpui-kit-assets = "=0.11.0"` is already
  there through gpui-component.
- Lints stay at `-D warnings`; follow them rather than `allow`.
- Each task ends with `mise run check` green and a commit.

## 1. Icon

**Files:** create `crates/loaf-desktop/linux/moe.loaf.chat.desktop`,
`crates/loaf-desktop/linux/moe.loaf.chat.png`; modify `startup.rs`
(`open_window`), `mise.toml` (`desktop`).

- PNG: `magick 'crates/loaf-desktop/macos/AppIcon.icns[0]' -resize 512x512`
  after checking which frame is 512 or larger.
- Entry: `Type=Application`, `Name=Loaf Chat`, `Exec=@EXEC@`,
  `Icon=moe.loaf.chat`, `StartupWMClass=moe.loaf.chat`,
  `Categories=Network;InstantMessaging;Chat;`, `Terminal=false`.
  `desktop-file-validate` passes.
- `open_window`: `app_id: Some(APP_ID.to_owned())` on Linux.
- `mise.toml` `desktop`, Linux branch: build, `install -Dm644` the PNG,
  `sed "s|@EXEC@|$PWD/target/debug/loaf-desktop|"` the entry into
  `~/.local/share/applications`, run the binary.
- Check: run it; the dock shows the icon.

## 2. Single instance

**Files:** create `crates/loaf-desktop/src/single_instance.rs` (Linux);
modify `main.rs`, `startup.rs`.

**Produces:**

```rust
pub enum Claim { First(Instance), Running }
pub fn claim(path: &Path) -> io::Result<Claim>;
impl Instance {
    /// Calls `on_launch` on a thread of its own for each later launch.
    pub fn listen(self, on_launch: impl Fn() + Send + 'static);
}
// startup.rs
fn socket_path(runtime_dir: Option<OsString>, data_dir: &Path) -> PathBuf;
```

Tests first, in `single_instance.rs`, each on a `TempDir`:

- `the_first_claim_binds`: `claim` → `First`.
- `a_second_claim_finds_it_running`: keep the first, claim again → `Running`.
- `a_stale_socket_is_replaced`: claim, drop it, claim → `First`.
- `a_later_launch_reaches_the_first`: `listen` with a sender into a
  `std::sync::mpsc` channel, `UnixStream::connect`, `recv_timeout(5 s)` is
  `Ok`.

In `startup.rs`: `socket_path` takes `XDG_RUNTIME_DIR` when absolute, else
the data folder (`instance.sock`), as `linux_data_dir` does; two tests.

`run()` on Linux, after logging and before `gpui_platform::application()`:
`Running` → log and return; `First` → `listen` into a
`tokio::sync::mpsc::unbounded_channel`, and inside `application.run` a
spawned task calls `refocus` per message; `Err` → log and carry on.

`refocus` loses its macOS cfg; `cx.activate(true)` stays macOS only (a no-op
that logs on Linux). `reopening_brings_the_window_forward` runs on both.

## 3. Window chrome

**Files:** modify `ui/drag_band.rs`, `ui.rs`, `app.rs`, `startup.rs`,
`Cargo.toml`.

**Produces:**

```rust
// ui/drag_band.rs, Linux
pub enum Chrome { Nothing, Band, BandAndControls }
impl Chrome {
    pub fn for_window(decorations: Decorations, maximized: bool, fullscreen: bool) -> Self;
}
```

Tests first: one per row of the spec's table, plus "a maximised window
keeps its controls" (gpui reports a maximised window as tiled on every
side) and, in `app.rs`, `the_sign_in_page_has_no_band_under_server_decorations`
(the test window is server-decorated).

Then:

- `drag_band` compiles on both. `DragBand::render` on Linux returns an
  empty element for `Chrome::Nothing`; double-click calls `zoom_window`;
  right-click calls `show_window_menu`; `BandAndControls` adds the
  controls row: `cx.button_layout()` or `WindowButtonLayout::linux_default()`,
  `left` at the start and `right` at the end, filtered by
  `window.window_controls()`. Each control is 44 × 44 with a gpui-component
  `Icon` (`WindowMinimize`, `WindowMaximize` or `WindowRestore` when
  maximised, `WindowClose`); hover fills with `theme.border`, close with
  `theme.accent` and `on_accent` text. A press on a control prevents the
  default and stops propagation, so the band doesn't take it as a drag.
- `app.rs`: `Root` adds the band on Linux too. The shadow and resize edges
  need nothing: gpui-component's `Root` already wraps the window in
  `window_border()`.
- `startup.rs`: `window_decorations: Some(WindowDecorations::Client)` on
  Linux; `application.with_assets(gpui_kit_assets::Assets)` on Linux.
- `Cargo.toml`: `gpui-kit-assets = "=0.11.0"` under Linux.
- Check by running on this machine (Umbriel): no controls. KDE: controls,
  drag, double-click, window menu, resize edges, maximise and restore.

## 4. Docs

- The macOS spec's "On Linux the window keeps its server title bar" line
  points at the Linux spec.

## Review fixes

Both reviews ran (correctness, code quality). Chris chose: wrap
gpui-component's `TitleBar` (Loaf components wrap gpui-component so the theme
applies globally), map every Loaf token into gpui-component's theme, and fix
the agreed findings. The double `window_border` is already removed.

### 5. Loaf's tokens in gpui-component's theme

**Files:** `ui/theme.rs`, `startup.rs` (`apply_appearance`),
`test_support.rs` (`themed_window`).

**Produces:** `Theme::install(self, cx: &mut App)`: sets the Loaf global and
writes the tokens into `gpui_component::Theme` through `Theme::update`;
`Theme::paint(&self, colors: &mut gpui_component::ThemeColor)` does the
mapping.

- Test first: `gpui_component_colours_take_loafs_tokens` paints a default
  `ThemeColor` with the light and dark themes and checks one colour per
  group: background, foreground, border, primary, danger, secondary hover,
  title bar, window border.
- `apply_appearance`: `sync_system_appearance` first (it reloads
  gpui-component's own colours for the mode), then `install`.
- `themed_window` installs instead of only setting the global.

### 6. `WindowChrome` wraps `TitleBar`

**Files:** rename `ui/drag_band.rs` to `ui/window_chrome.rs`; `app.rs`.

- macOS: the drag band, unchanged, as `WindowChrome`.
- Linux: `WindowChrome` is an absolutely placed, full-width wrapper around
  `gpui_component::TitleBar`, styled unpainted, borderless, 44 px tall. Its
  controls, drag, double-click, window menu and button layout are
  gpui-component's. My `linux_band`, `controls` and `control` go.
- `Chrome` loses `Band`: a window tiled on every side gets `Nothing`, since
  `TitleBar` can't hide its controls. Variants: `Nothing`, `TitleBar`.
- `Root::render` decides (`Chrome::for_window` on Linux) whether to add
  `WindowChrome`; macOS always adds it.
- Test: `WindowChrome` rendered in a window has bounds 44 px tall.

### 7. A backstop for tiling compositors

- `Desktop::from_xdg_current_desktop(Option<&OsStr>) -> Desktop`
  (`Tiling` for Hyprland, niri, sway, river, i3, bspwm, Umbriel; else
  `Stacking`), parsing the colon-separated list case-insensitively.
- `Chrome::for_window` takes the `Desktop`; `Tiling` gives `Nothing`.
- Tests: each listed name, a colon list (`Hyprland:wlroots`), KDE, unset.

### 8. Single instance

- `claim` creates the socket's folder; connects; `ConnectionRefused`
  removes the stale file and binds; `NotFound` binds; any other error is
  returned.
- Tests first: `a_socket_in_a_missing_folder_binds`,
  `a_socket_it_cannot_reach_is_left_alone` (mode `000` on a live socket:
  `Err`, and the file still exists).
- `listen` stops on an accept error, logging it.
- `startup.rs`: `claim_instance` only claims; `launches(instance)` makes
  the channel; `run` matches the `Claim`. Socket name `{APP_ID}.sock`. The
  second launch logs "told it about this launch". Rewrap the `refocus` doc.

### 9. `install-desktop-entry`

- `mise.toml`: a Linux task that builds and installs the entry and icon,
  `Exec` quoted, substituted in bash rather than `sed`; `desktop` calls it.

## Second review fixes

Chris chose: register Loaf `ThemeConfig`s (I1); `WindowChrome` decides
whether it shows (reversing round one's Q3); keep `From` for `Desktop`; fix
the agreed set; note I2 and M5.

### 10. Loaf's theme as gpui-component's themes

**Files:** `ui/theme.rs`, `startup.rs`, `test_support.rs`.

- `Theme::config(&self, name, mode) -> gpui_component::ThemeConfig`: the
  base colours as hex (`Colorize::to_hex`); gpui-component derives the rest,
  hover shades included, when it applies the config.
- `Theme::register(cx)`: sets gpui-component's `light_theme` and
  `dark_theme` to Loaf's. Called once after `gpui_component::init`, and in
  `themed_window`. `paint` and `install` go.
- `apply_appearance`: `sync_system_appearance` (applies Loaf's config for the
  mode), then sets Loaf's global.
- Tests first, in each appearance (no window needed): gpui-component's
  `background`, `danger` and a derived colour (`list`, from `background`)
  match Loaf's tokens by hex.

### 11. The chrome decides for itself

**Files:** `ui/window_chrome.rs`, `app.rs`, `startup.rs`, `test_support.rs`.

- `WindowState { decorations, maximized, fullscreen }` (C1);
  `Chrome::for_window(WindowState, Desktop)`; `Chrome` private (C2).
- `Desktop` is a gpui global, set once in `run` from `Desktop::current()`,
  which reads `XDG_CURRENT_DESKTOP`, `XDG_SESSION_DESKTOP` and
  `DESKTOP_SESSION` (M3, M4). `themed_window` sets `Desktop::Stacking`.
- Linux `WindowChrome::render` draws `title_bar()` only for
  `Chrome::TitleBar`; `Root` adds `WindowChrome` on both platforms (B1).
- `SELECTOR` is an ordinary const used by both renders (C5).
- Tests first: in `app.rs`, a client-decorated window gets the chrome
  (`simulate_window_decorations_change`); the 44 px test renders
  `title_bar()`; the tiler test checks a mixed-case name and a colon list
  instead of copying the list (C4).

### 12. Small fixes

- `listen_for_launches` (B2, M10); the mode-`000` socket test skips as root
  (M7); `&` and `%` join the `Exec` note (M8); the plan's Architecture line.
- Spec: I2 (a left button layout draws navy on the sign-in panel in light
  mode) and M5 (the top 44 px take window gestures) as known limits; both,
  plus button size and corner clipping, on the KDE checklist.

## Third review fixes

Chris chose: the agreed set; tilers stay a list (no crate covers it:
`detect-desktop-environment` knows only Hyprland and Sway), made fuller.

### 13. Theme

- `Theme::config(mode, cx)` picks the tokens, the name and gpui-component's
  stock syntax colours for the mode (B2, M1); `scrollbar_thumb` is
  `border_strong` (M2); `register` applies the current mode itself (M3).
- Tests first: registering alone shows Loaf's background; per mode, the
  translucent `accent`, the thumb, and a highlight theme of the same mode.

### 14. Chrome and single instance

- `names_a_tiler(value) -> bool` replaces `From<Option<&OsStr>> for Desktop`
  (B3); the list grows to 22 Wayland and X11 tilers.
- `Instance::launches(self) -> UnboundedReceiver<()>` replaces `listen` and
  `startup::listen_for_launches` (B1). Test first: a connection arrives on
  the receiver.
- C1 imports, C2 the server-decorations test's comment.

### 15. Assets on both platforms

- `with_assets(gpui_kit_assets::Assets)` loses its Linux gate, and the
  dependency moves to the shared table (M5): the spinner draws
  `icons/loader.svg` from it on macOS too.
- `.cargo/config.toml` goes in a commit of its own (M7).

## Fourth review fixes

Chris chose the agreed set.

### 16. Round four

- `names_a_tiler` reads a session file's path by its last part (M1, test
  first); `scroll` joins the list, `awesome` gets a note (M2); the list is a
  slice, and the spec drops its count (M3, C2).
- The accept loop carries on after `ConnectionAborted` (M4).
- The spec says a listed tiler's floating client-side window keeps the
  shadow and resize edges (M5).
- `impl From<&Theme> for ThemeConfigColors` holds the token mapping;
  `config` picks the mode's tokens, name and syntax colours (B1).
- `window_chrome/linux.rs` and `window_chrome/macos.rs`, each gated once
  (C1); the macOS code moves unchanged.
- `apply_appearance` has one accurate doc comment (C3); the title bar's
  column wrapper says what it does (C4).

## Fifth review fixes

Chris chose all five.

### 17. Round five

- The chrome fetches `Desktop` itself with `default_global` (its `Default`
  reads the environment), so nothing else sets it up; tests still set
  `Stacking` (Q-B1). Test first: a window with the chrome and no setup draws.
- `startup.rs`'s comment points at `WindowChrome`; `names_a_tiler` uses
  `rsplit_once`; `refocus_brings_the_window_forward`; the `refresh()` in
  `apply_appearance` says it also redraws the chrome.

## Sixth review fixes

Chris chose all five, then one final round of the three reviews.

### 18. Round six

- `the_chrome_needs_no_setup` asserts the chrome stored its desktop.
- `Desktop::current(cx)` reads the global, or reads the environment once
  (`from_environment`) and stores it, so gpui notifies once rather than at
  every frame; `Default for Desktop` goes.
- `Theme::apply(appearance, window, cx)` wears both themes; `apply_appearance`
  and `themed_window` call it.
- The list's doc and `Desktop::Tiling`'s say Loaf draws no title bar on
  tilers and on window managers that draw their own.
- `#[cfg(all(test, target_os = "linux"))]` on the test-only re-export.

## Seventh review fixes

Chris chose 1–3.

### 19. Round seven

- `Theme::apply(appearance, cx)`: gpui-component ignores the window.
- The chrome redraws itself on an appearance change (which is how gpui
  reports a decorations change), holding an `observe_window_appearance`
  subscription in `window.use_state`, as gpui-component's `TitleBar` does for
  its button layout. `apply_appearance` loses its redundant `refresh()`.
  Test first: `client_decorations_get_the_chrome` without its manual refresh.
- `awesome` moves to the end of the list with its note; `Desktop`'s doc says
  what it is.

## Eighth review

Only wording: `Redraw`'s doc says why the chrome watches for itself;
`the_chrome_needs_no_setup` is `the_chrome_reads_the_desktop_itself`. Reviews
stop here; the KDE hand check remains.
