# Windows Text Client Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `loaf-desktop` builds for `x86_64-pc-windows-msvc`, a Windows CI job builds and tests it on every PR and uploads the exe, and on Windows the app works as a text client.

**Architecture:** The module gates and dependency tables that say "macOS or Linux" widen to include Windows. The call stack (LiveKit, `loaf-codecs`, camera, screen capture) stays behind "not Windows", and Windows gets a media engine that carries nothing. Each Windows port is a crate the design names; nothing is `unsafe` of ours. Logic that can be written as a plain function is compiled under `cfg(any(target_os = "windows", test))`, as `updates/flatpak.rs` is today, so its tests run on the Mac.

**Tech Stack:** Rust 1.100, GPUI (`gpui-pre` 0.3.14, `gpui-pre-windows` vendored), gpui-component 0.11, `windows-native-keyring-store` 1.1.0, tokio named pipes, `windows` 0.62 (WinRT `UISettings`), `cargo-xwin`, mise, GitHub Actions.

**Spec:** `docs/superpowers/specs/2027-01-01-windows-text-client-design.md`

## Global Constraints

- Base: PR 67, `claude/auto-update-adf8be` at `1ecc8bcc`. The PR targets that branch.
- Windows 11, x64 only. No Windows 10 workarounds.
- `unsafe_code = "forbid"` holds. No FFI of ours.
- New dependencies, and no others: `windows-native-keyring-store = { version = "=1.1.0", default-features = false }`, `windows` at `0.62` with the feature `UI_ViewManagement`, tokio's `net` feature. A need for any other crate, a fork, or a dropped feature stops the work and goes to Chris.
- `gpui-pre-windows` is vendored in `vendor/gpui-pre-windows` with one line changed (it fills in `GpuSpecs::imports_gpu_buffers`).
- Nothing changes in what macOS or Linux do. `release.yml` is not touched. The Linux CI job's steps are not touched.
- Copy, exactly: "couldn't open Credential Manager"; "Credential Manager failed: {message}."; "Calls aren't on Windows yet."; "Credential Manager has no store for this Windows session."; "Couldn't save your sign-in: Credential Manager has no store for this Windows session."
- Every runnable step is a mise task; tools run through `mise exec --`.
- Code under `features/` draws only with `ui/` components.
- Workspace lints: no `unwrap`/`expect`/`panic`/indexing outside tests, no `as` casts, lints silenced only with `#[expect]` and a reason. Comments say what a thing does.
- No tests of constants: no test asserts a label or a one-line lookup against its own literal.
- Pushes need Chris present and his OK each time: one push command per round.
- Commit trailer: `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

1. `APPDATA` unset (a stripped environment): the data folder is `AppData\Roaming` under home, not a relative path. Test in Task 2.
2. Two launches in the same instant: one runs, the other exits. `first_pipe_instance` decides it; test in Task 3 (`a_second_creator_finds_it_running`).
3. A launch while the running copy is between two accepts (the pipe exists and is busy): that launch counts as "running" and exits, and opens no second copy. Test in Task 3.
4. `USERNAME` unset: the pipe name has no user part and the app still claims it. Test in Task 3 (`pipe_name`).
5. No TLS backend named before the first connection on Windows: rustls panics. Test in Task 6 (`startup_names_the_tls_backend`).

## File Structure

| File | What it holds |
|---|---|
| `mise.toml` | The Windows target, `cargo-xwin`, tasks `windows:lint`, `windows:build`, `windows:test`, `windows:check` |
| `crates/loaf-desktop/Cargo.toml` | Shared table for all three systems; a "not Windows" table for the call stack; a Windows table |
| `src/lib.rs`, `src/main.rs` | Gates widened; the Windows subsystem attribute |
| `src/startup.rs` | `windows_data_dir`, "Windows", the title bar options, the claim, the TLS backend |
| `src/single_instance.rs` | `Claim`, and the module per system |
| `src/single_instance/unix_socket.rs` | Today's file, moved |
| `src/single_instance/named_pipe.rs` | The Windows pipe |
| `src/platform.rs` | `ports()` for Windows; `carries_calls()`; the `PictureFrames` each system has |
| `src/platform/no_calls.rs` | `NoCalls` (a `MediaEngine`) and Windows's `PictureFrames` |
| `src/platform/secret_store.rs` | The Windows `Store` |
| `src/platform/device_access.rs` | `GuardedDevice` and `settings()` on Windows; asking stays macOS and Linux |
| `src/ui/window_chrome.rs`, `window_chrome/titled.rs`, `window_chrome/windows.rs` | The bar Linux and Windows share; Windows's chrome |
| `src/ui/fonts.rs` | No embedded emoji on Windows; `EMOJI` is "Segoe UI Emoji" |
| `src/ui/motion/reduced.rs` | `UISettings::AnimationsEnabled` |
| `src/quit.rs` | Ctrl+Q for everything but macOS |
| `src/updates.rs` | No updater on Windows |
| `src/messages.rs` | The Windows lines |
| `src/features/shell.rs`, `features/shell/voice_pane.rs` | No join on Windows; the pane's note |
| `tests/integration/*` | Built for Windows, without `voice`, `video`, `share`, `updates` |
| `.github/workflows/ci.yml` | The `windows` job |

---

### Task 0: The card

- [ ] **Step 1:** `basecamp cards move 10651198440 --to "In progress" --in 49261264 --card-table 10406664125 --json`. Expected: the card's column is "In progress".

### Task 1: The Windows check runs

**Files:**
- Modify: `mise.toml`

**Interfaces:**
- Produces: `mise run windows:check`, which every later task runs.

- [ ] **Step 1: Add to `mise.toml`.** `rust` gains `targets = "x86_64-pc-windows-msvc"`. `[tools]` gains `"ubi:rust-cross/cargo-xwin"` (a prebuilt binary; pin the newest release's version). Four tasks, with the descriptions the spec's table gives:

```toml
[tasks."windows:lint"]
run = "cargo clippy -p loaf-core -p loaf-desktop --all-targets --locked -- -D warnings"

[tasks."windows:build"]
run = "cargo build -p loaf-desktop --release --locked"

[tasks."windows:test"]
run = "cargo nextest run -p loaf-core -p loaf-desktop --locked"

[tasks."windows:check"]
env = { AWS_LC_SYS_PREBUILT_NASM = "1" }
run = "cargo xwin clippy -p loaf-core -p loaf-desktop --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings"
```

- [ ] **Step 2: Run it on the tree as it is** (on the Mac; on chris-pc per `building-on-chris-pc.md` if the Mac lacks LLVM's `clang-cl`, `lld-link`, `llvm-rc`, which `brew install llvm` provides).

Run: `mise install && mise run windows:check`
Expected: PASS. Today `loaf-desktop` is empty on Windows, so this proves the toolchain and that `loaf-core` (matrix-sdk, SQLite, AWS-LC) compiles for Windows. If `loaf-core` fails, fix inside `loaf-core` or stop and bring it to Chris per the Global Constraints.

- [ ] **Step 3:** `mise run lint` on the Mac. Expected: PASS.
- [ ] **Step 4: Commit** `build: a Windows type-check from macOS and Linux, and the tasks a Windows runner runs`.

### Task 2: The data folder on Windows

**Files:**
- Modify: `crates/loaf-desktop/src/startup.rs`
- Modify: `docs/superpowers/specs/2027-01-01-windows-text-client-design.md` (the data folder paragraph: `APPDATA` as it is set; `AppData\Roaming` under home when it is unset. No rule about a relative value: Windows has no spec that asks for one.)

**Interfaces:**
- Produces: `fn windows_data_dir(appdata: Option<OsString>, home: Option<PathBuf>) -> PathBuf`, under `cfg(any(target_os = "windows", test))`.

- [ ] **Step 1: Failing tests** in `startup.rs`'s `unit_tests`:

```rust
#[test]
fn appdata_holds_the_data() {
    let dir = super::windows_data_dir(Some("roaming".into()), Some("home".into()));
    assert_eq!(dir, Path::new("roaming").join("moe.loaf.chat"));
}

#[test]
fn without_appdata_the_data_is_in_the_homes_roaming_folder() {
    let dir = super::windows_data_dir(None, Some("home".into()));
    assert_eq!(dir, Path::new("home").join("AppData").join("Roaming").join("moe.loaf.chat"));
}
```

- [ ] **Step 2:** `mise exec -- cargo nextest run -p loaf-desktop --lib startup`. Expected: FAIL, `windows_data_dir` not found.
- [ ] **Step 3: Implement** `windows_data_dir`, shaped like `linux_data_dir`.
- [ ] **Step 4:** same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(desktop): where the data folder is on Windows`.

### Task 3: One copy at a time, over a named pipe

**Files:**
- Move: `src/single_instance.rs` → `src/single_instance/unix_socket.rs` (its code and tests, unchanged)
- Create: `src/single_instance.rs` (module doc, `Claim`, the two `mod`s, re-exports)
- Create: `src/single_instance/named_pipe.rs`
- Modify: `crates/loaf-desktop/Cargo.toml` (tokio `net`, for Windows), `src/lib.rs` (`mod single_instance` for Linux and Windows)

**Interfaces:**
- Produces, same on both systems: `pub enum Claim { First(Instance), Running }`, `Instance::listen_for_launches(self) -> UnboundedReceiver<()>`.
- Unix keeps `claim(path: &Path) -> io::Result<Claim>` and `claim_once_free(path, patience)`.
- Windows: `pub fn pipe_name(user: Option<OsString>) -> String` gives `\\.\pipe\moe.loaf.chat.<user>`, or `\\.\pipe\moe.loaf.chat` with no user; `pub fn claim(name: &str) -> io::Result<Claim>`.

- [ ] **Step 1: Move the Unix file** and write the new `single_instance.rs`. Run `mise exec -- cargo nextest run -p loaf-desktop --lib single_instance` on chris-pc. Expected: PASS, the same tests as before.

- [ ] **Step 2: Windows tests** in `named_pipe.rs` (they run on the runner only). Each claims a name of its own: `pipe_name(Some(format!("test-{}", <random 16 alphanumerics>).into()))`.

```rust
#[test]
fn the_pipe_is_named_for_its_user() {
    assert_eq!(pipe_name(Some("chris".into())), r"\\.\pipe\moe.loaf.chat.chris");
    assert_eq!(pipe_name(None), r"\\.\pipe\moe.loaf.chat");
}
#[test] fn the_first_claim_creates_the_pipe()          // matches!(claim(&name)?, Claim::First(_))
#[test] fn a_second_claim_finds_it_running()            // first held; second is Claim::Running
#[test] fn a_second_creator_finds_it_running()          // first held; create_first(&name) is Err, and claim is Running
#[test] fn a_claim_while_the_pipe_is_busy_finds_it_running() // first held and not listening, one client connected; claim is Running
#[test] fn a_claim_after_the_holder_has_gone_creates_it_again() // drop the first; claim is First
#[tokio::test] async fn a_later_launch_reaches_the_first() // listen_for_launches; claim again; recv within 5 s
```

- [ ] **Step 3: Implement.**
  - `claim`: open `name` as a client with `std::fs::OpenOptions` (read and write). `Ok` is `Running`. `io::ErrorKind::NotFound` goes on to create. Raw OS error 231 (`ERROR_PIPE_BUSY`, a named constant) is `Running`. Anything else is the error.
  - Create: a current-thread tokio runtime with IO enabled; inside it `tokio::net::windows::named_pipe::ServerOptions::new().first_pipe_instance(true).create(name)`. If that fails, try the client open once more: `Ok` or busy is `Running`, else return the create's error.
  - `Instance` holds the runtime and the server. `listen_for_launches` moves both to a thread: loop `server.connect().await`, send `()`, `server.disconnect()`; stop when the receiver is gone or `connect` fails (logged, as the Unix one does).

- [ ] **Step 4:** `mise run windows:check`. Expected: PASS (the module is compiled for Windows from `lib.rs`; nothing calls it yet, so gate the `mod` with an `#[expect(dead_code)]` only if the lint asks, and remove it in Task 6).
- [ ] **Step 5:** Mac: `mise run lint`. Expected: PASS.
- [ ] **Step 6: Commit** `feat(desktop): one copy at a time on Windows, over a named pipe`.

### Task 4: The voice pane's note

**Files:**
- Modify: `src/features/shell/voice_pane.rs`, `src/messages.rs`

**Interfaces:**
- Produces: `VoicePane::note(self, words: impl Into<SharedString>) -> Self`; `messages::CALLS_NOT_ON_WINDOWS: &str = "Calls aren't on Windows yet."`.

- [ ] **Step 1: Failing test** in `voice_pane.rs`'s tests, in the style of the tests there: a pane built with `.note("no calls here")` draws `text no calls here`, between the header and the people; a pane without a note draws no such text.
- [ ] **Step 2:** `mise exec -- cargo nextest run -p loaf-desktop --lib voice_pane`. Expected: FAIL, no `note`.
- [ ] **Step 3: Implement.** A field `note: Option<SharedString>`; drawn under `PaneHeader` as `Text::new(TextStyle::Caption, note).tone(Tone::Muted)`, padded as the pane's other content is. Add the message constant.
- [ ] **Step 4:** same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(desktop): a voice channel's pane can carry a note`.

### Task 5: The media engine that carries nothing

**Files:**
- Create: `src/platform/no_calls.rs`, declared in `platform.rs` under `cfg(any(target_os = "windows", test))`

**Interfaces:**
- Produces: `pub struct NoCalls` (`Default`), `impl MediaEngine for NoCalls`; `pub struct PictureFrames` (`Clone`, `Default`) with `pub fn feed(&self, id: PictureId) -> Option<VideoFeed>` and `pub fn set_drawn(&self, drawn: &[PictureId])`; `NoCalls::picture_frames(&self) -> PictureFrames`.

- [ ] **Step 1: Failing tests** in `no_calls.rs`:

```rust
#[tokio::test]
async fn connecting_fails_and_says_why() {
    let result = NoCalls.connect("wss://livekit.loaf.example", "token", MediaEncryption::None).await;
    assert_eq!(result.err(), Some(MediaError::Other { message: "calls aren't built for Windows yet".to_owned() }));
}

#[test]
fn the_screen_cant_be_shared() {
    assert_eq!(NoCalls.screen_sharing(), ScreenSharing::Unavailable);
}
```

(`Box<dyn MediaConnection>` has no `Debug`; compare through `.err()`.)

- [ ] **Step 2:** `mise exec -- cargo nextest run -p loaf-desktop --lib no_calls`. Expected: FAIL to compile.
- [ ] **Step 3: Implement.** `audio_devices` and `cameras` return the core's empty values (read `loaf_core::calls` for how an empty `AudioDevices` and `Cameras` are made; if `AudioDevices` can't be empty, return its error with the same message). `choose_input`/`choose_output` return `Ok(())`; the setters do nothing.
- [ ] **Step 4:** same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(desktop): a media engine for a build without calls`.

### Task 6: The app compiles for Windows

One compile unit: the gates open together. Work file by file; the task's gate is `mise run windows:check` and, on the Mac, `mise run check`.

**Files:** every file in the File Structure table not yet touched, except the tests and `ci.yml`.

**Interfaces:**
- Consumes: Tasks 2 to 5.
- Produces: `platform::carries_calls() -> bool` (`cfg!(not(target_os = "windows"))`); `platform::PictureFrames` (re-exported from `media_engine` or `no_calls` by system), which `bridge.rs` and `lib.rs` name in place of `platform::media_engine::PictureFrames`.

- [ ] **Step 1: Failing tests, written first.**
  - `startup.rs`, any system, for Review Focus 5:

```rust
#[test]
fn startup_names_the_tls_backend() {
    super::choose_tls_backend();
    assert!(rustls::crypto::CryptoProvider::get_default().is_some());
}
```

  with `choose_tls_backend` under `cfg(any(target_os = "windows", test))`. Run it: FAIL, not found.
  - `ui/window_chrome/windows.rs` (runner only), in the style of `linux.rs`'s tests: the chrome draws `SELECTOR` in a windowed window; it draws nothing in fullscreen; a trailing control is drawn inside the bar.
  - `ui/motion/reduced.rs` (runner only): the macOS test, its `cfg` widened to Windows.

- [ ] **Step 2: `Cargo.toml`.** The shared table's `cfg` becomes `any(macos, linux, windows)` and loses `livekit`, `livekit-signaling`, `sync_wrapper`, `loaf-codecs`, which move to a table for `any(macos, linux)`. `rand` moves from Linux's table to the shared one. A Windows table: `gpui_platform` with no extra features, `windows-native-keyring-store`, `windows`, tokio with `net`. The dev-dependency table widens the same way; `http` stays with the call stack's systems.

- [ ] **Step 3: `lib.rs`, `main.rs`.** Gates removed where all three systems have the module; `single_instance` for Linux and Windows; the `media_engine` re-exports (`PictureSubscription`, `Wanted`) for macOS and Linux; `PictureFrames` from `platform`. `main.rs`: one `main`, and `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]`.

- [ ] **Step 4: `platform.rs` and its modules.** `media_engine`, `camera`, `screen_capture`, `pixels` for macOS and Linux; `loopback` for Linux and Windows; `ports()` on Windows builds `Keychain`, `Loopback`, `NoCalls`. `device_access.rs`: `access` and `is_allowed_already` stay macOS and Linux; `Access` with them; `settings()` compiles everywhere. `secret_store.rs`: `use windows_native_keyring_store::Store` on Windows, and a Windows `platform_error` that returns `None`.

- [ ] **Step 5: `startup.rs`.** `OS_NAME` "Windows"; `data_dir()` on Windows calls `windows_data_dir(var_os("APPDATA"), home_dir())`; `titlebar()` on Windows is the title with `appears_transparent: true`; the claim, and `refocus_on_launch`, for Linux and Windows (`claim_instance` on Windows is `named_pipe::claim(&pipe_name(var_os("USERNAME")))`); `choose_tls_backend()` called first thing in `run` on Windows.

- [ ] **Step 6: The rest.** `quit.rs`: `ctrl-q` under `not(macos)`. `fonts.rs`: on Windows no `EMOJI_FILE`, `EMOJI` is `"Segoe UI Emoji"`, and `register` adds the seven files. `reduced.rs`: Windows `read` sets `cx.set_reduce_motion(!UISettings::new()?.AnimationsEnabled()?)`, logging a failure at debug. `updates.rs`: `start` returns at once on Windows (gate whatever then has no caller). `messages.rs`: the Windows lines from the Global Constraints, by `cfg`, beside the lines they stand in for; `restore_cause` and `finish_error` read them. `window_chrome`: move `title_bar` and `trailing_in_bar` into `titled.rs` for Linux and Windows (on Windows the buttons are always at the end); `windows.rs` renders the bar unless `window.is_fullscreen()`, and `trailing_alone` then.

- [ ] **Step 7: The shell.** In `features/shell.rs`: `join_call` returns before joining when `!platform::carries_calls()`; where the pane is built, `.note(messages::CALLS_NOT_ON_WINDOWS)` under the same condition.

- [ ] **Step 8:** `mise run windows:check`. Expected: PASS. Anything in `vendor/gpui-pre` or a dependency that doesn't compile for Windows: stop, and bring it to Chris with the error.
- [ ] **Step 9:** Mac: `mise run check`. Expected: PASS, with `startup_names_the_tls_backend` among the tests.
- [ ] **Step 10: Commit** `feat(desktop): the app builds for Windows as a text client`.

### Task 7: The tests build for Windows

**Files:**
- Modify: `tests/integration/main.rs`, `support.rs`, `app.rs`, `channel_list.rs` or wherever the voice row tests sit; `src/test_support.rs`

- [ ] **Step 1: A Windows test** in the integration suite (runner only), beside the existing test that clicks a voice channel's row: on Windows, clicking the row shows `text Calls aren't on Windows yet.` and the fake media engine was asked for no connection.
- [ ] **Step 2: Widen the gates.** `main.rs`'s crate gate includes Windows; `share`, `video`, `voice`, `updates` are declared for macOS and Linux only. `CLEAR_FIELD` is `ctrl-a backspace` under `not(macos)`. The chrome tests in `app.rs` run on Windows too. Existing tests that assert a join after a row click are for macOS and Linux.
- [ ] **Step 3:** `mise run windows:check`. Expected: PASS (`--all-targets` compiles the tests).
- [ ] **Step 4:** Mac: `mise exec -- cargo nextest run -p loaf-desktop`. Expected: PASS, same count as before plus the new tests.
- [ ] **Step 5: Commit** `test(desktop): the integration tests build for Windows`.

### Task 8: The Windows CI job

**Files:**
- Modify: `.github/workflows/ci.yml` (the `windows` job, exactly as the spec writes it; the file's head comment says two runners)
- Modify: the spec, for anything Tasks 1 to 7 decided that it doesn't say

- [ ] **Step 1:** Add the job.
- [ ] **Step 2: Linux, on chris-pc** (per `building-on-chris-pc.md`): `mise run lint` and `mise run test`. Expected: PASS, with only the failure that note names as known.
- [ ] **Step 3: Mac:** `mise run check`. Expected: PASS.
- [ ] **Step 4: Commit** `ci: a Windows runner builds, tests and uploads the app`.

### Task 9: The first Windows runs

- [ ] **Step 1:** Ask Chris for the push, once: `git push -u origin claude/windows-text-client-2d6ef7`, then open the PR as a draft against `claude/auto-update-adf8be` so the job runs.
- [ ] **Step 2:** Read the `windows` job's result (`gh run view`, not a loop). For each failure: fix, `mise run windows:check`, commit. Batch the fixes; each further push is asked of Chris again.
- [ ] **Step 3:** Record in the job's comment in `ci.yml` the cold time measured and the timeout it justifies, and note the Linux job's time before and after (the two extra `mise install` downloads). If they cost more than a few seconds, move them out of `[tools]` into `windows:check`.
- [ ] **Step 4:** If GPUI's test window can't run on the runner, gate the tests that need one off Windows and list them for the report. If the Credential Manager round trip can't run there, leave it a test run on request and say so.
- [ ] **Step 5:** Give Chris the artifact's link and the checklist from the spec's "What no test covers" for his two users.

### Task 10: Review and the PR

- [ ] **Step 1:** `superpowers:requesting-code-review`: one fresh reviewer over the whole branch (`1ecc8bcc..HEAD`). Fix Critical, Important and code-shape findings in one batch; a second round only over new behaviour.
- [ ] **Step 2:** `superpowers:verification-before-completion`: `mise run check` on the Mac, `mise run lint` and `mise run test` on chris-pc, the `windows` job green.
- [ ] **Step 3:** Mark the PR ready, its body naming what was and was not verified on Windows, every feature absent there, and the card's URL; `gh stack link 68 <PR number>`; card to "Code Review".
- [ ] **Step 4:** Remove the clone and build folder on chris-pc and this worktree's `target/`.
