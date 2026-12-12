# Desktop sign-in (macOS) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `loaf-desktop` opens on macOS, restores a stored session or shows
the navy-panel sign-in screen with loaf.moe discovered, and signs in by
`ASWebAuthenticationSession` or password with every Core error in words.

**Architecture:** A GPUI app. `bridge` owns a tokio runtime and is the only
code that calls `loaf-core`; one sign-in entity holds the screen state enum
and Core's handles; views render it through a small `ui` kit over
gpui-component. `platform` holds the Keychain `SecretStore` and the
`ASWebAuthenticationSession` `AuthBrowser`.

**Tech Stack:** Rust 1.100, `gpui-pre` 0.3.14 + `gpui-pre-platform` 0.3.14
(`gpui_platform::application()`), `gpui-component` 0.11.0, tokio,
`keyring-core` 1.1 + `apple-native-keyring-store` 1.0 (`keychain`) +
`security-framework` 3.7 (for the OSStatus), objc2 0.6 family
(`objc2-authentication-services` 0.3, `objc2-app-kit`, `objc2-foundation`,
`block2`, `dispatch2`), `tracing-appender`; dev: `gpui-pre` `test-support`,
`matrix-sdk` 0.19.1 `testing`, `wiremock`, `tempfile`.

**Spec:** `docs/superpowers/specs/2026-11-29-sign-in-desktop-design.md`
(and the Core API in `2026-11-22-sign-in-core-design.md`).

## Global Constraints

- macOS only: every dependency of `loaf-desktop` sits under
  `[target.'cfg(target_os = "macos")'.dependencies]` (dev-deps likewise);
  `main.rs` declares its modules `#[cfg(target_os = "macos")]` and has an
  empty `main` otherwise. `ci.yml` and the existing mise tasks don't change.
- No `loaf-core` changes.
- Lints: workspace pedantic + restriction, `-D warnings`; no unwrap, expect,
  panic or indexing outside tests; silencing is `#[expect(lint, reason)]`.
  A restriction lint that rejects idiomatic GPUI code (layout float math,
  builder chains) is allowed in the workspace table with its reason on the
  same line, as the existing ones are.
- `unsafe_code` goes from `forbid` to `deny` in the workspace (forbid can't
  be lifted per module, and a crate can't mix `workspace = true` with its
  own lints); only `platform/auth_browser.rs` carries
  `#[expect(unsafe_code, reason = "…")]`, each block with a `// SAFETY:`.
- Every runnable step is a mise task; `mise exec -- cargo` for one-offs.
- Copy is lowercase and exactly as the spec's tables give it.
- Data dir `~/Library/Application Support/moe.loaf.chat`; keychain service
  `moe.loaf.chat`; device name `Loaf Chat on macOS`; redirect
  `moe.loaf.chat:/callback`.
- Window 960 × 620 default, 760 × 520 minimum, titled "Loaf Chat"; theme
  follows the system appearance live.
- Before launching the app: `pgrep -fl "Loaf Chat"`. The unbundled binary
  shares nothing with the installed app, but never foreground it with
  `open`.
- Specs stay current: any decision that departs from the spec edits it in
  the same commit.
- Comments and commits say what the code does.

## Review Focus

1. **Double press.** A second click on "sign in" or a browser button while
   one runs must not start a second sign-in (Core would say `Busy`): the
   controls are disabled while running. Test in Task 8 and Task 10.
2. **Stale lookups.** Typing on after a slow `discover` must never show the
   older server's result over the newer text. Test in Task 9.
3. **Pasted whitespace.** A server or user id pasted with spaces or a
   trailing newline still prefills and discovers. Test in Task 6.
4. **Countdown vs editing.** Editing the fields during a rate limit keeps
   the button disabled until zero. Test in Task 8.
5. **Window closed mid-sheet.** Quitting or closing the window while the
   macOS sheet is up cancels it without a crash. Manual check in Task 2.

---

### Task 1: App shell boots

**Files:**
- Modify: `Cargo.toml` (workspace `unsafe_code = "deny"`, any GPUI lint allowances), `mise.toml` (task `desktop`), `crates/loaf-desktop/Cargo.toml`, `crates/loaf-desktop/src/main.rs`
- Create: `crates/loaf-desktop/src/app.rs`, `src/bridge.rs`, `src/ui.rs`, `src/ui/theme.rs`, `src/ui/fonts.rs`, `crates/loaf-desktop/assets/fonts/*` (from `origin/main:assets/fonts`: `Lora[wght].ttf`, `Lora-Italic[wght].ttf`, `Outfit[wght].ttf`, `IBMPlexMono-{Regular,Medium,SemiBold,Italic}.ttf`, the three `OFL-*.txt`)

**Interfaces:**
- Produces: `bridge::Bridge { runtime: tokio::runtime::Runtime, core: Arc<Core> }` as a GPUI `Global`; `bridge::start(platform: Platform) -> Result<Bridge, StartError>` (builds the multi-thread runtime, `block_on(Core::start(..))`); `ui::theme::Theme` (`Global`, `fn for_appearance(WindowAppearance) -> Theme`) with the token fields the spec's UI kit lists; `ui::fonts::register(cx: &mut App) -> Result<(), FontError>` (`FontError` wraps GPUI's font error); `app::Root` view (shows a plain "loaf" heading for now).

- [ ] **Step 1:** Add the deps (macOS-gated) and `[tasks.desktop] run = "cargo run -p loaf-desktop"`; `mise run build` compiles.
- [ ] **Step 2:** Write `theme` test `light_and_dark_tokens`: `Theme::for_appearance(Light).surface == rgb(0xFFF7ED)`, `.accent == rgb(0xd62828)`, `.panel == rgb(0x003049)`; dark `.surface == rgb(0x000016)`, panel unchanged. Run, see it fail.
- [ ] **Step 3:** Implement `Theme` from the design-system tokens (`primary-*`, `accent-*`, cream surface, border `#E5E7EB`, muted `#6B7280`, radii 12/16/full, accent glow); run, pass.
- [ ] **Step 4:** Implement `main`: tracing to `data_dir/logs` (daily rotation), `bridge::start` with placeholder ports (a `SecretStore` and `AuthBrowser` that return `Unavailable`/`CouldntOpen`, replaced in Tasks 2–3), `gpui_platform::application().run`, `gpui_component::init`, fonts, theme from `window.appearance()` updated in `observe_window_appearance`, window options from Global Constraints, `Root`. A `StartError` opens the "couldn't create the data folder at <path>" face with "try again" re-running `bridge::start`.
- [ ] **Step 5:** `pgrep -fl "Loaf Chat"`, then `mise run desktop`; screenshot the window in light and dark (computer-use `app_screenshot`). Lora renders in the heading.
- [ ] **Step 6:** `mise run check` passes; commit `feat(desktop): app shell, theme and fonts`.

### Task 2: macOS `AuthBrowser`

**Files:**
- Create: `crates/loaf-desktop/src/platform.rs`, `src/platform/auth_browser.rs`

**Interfaces:**
- Consumes: `loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError}`.
- Produces: `platform::auth_browser::WebAuthSheet` (unit struct, `impl AuthBrowser`); `fn callback_result(url: Option<Url>, error_code: Option<isize>) -> Result<Url, AuthBrowserError>` (pure).

- [ ] **Step 1:** Tests: `redirect_is_apple_callback` (`redirect_uri()` is `moe.loaf.chat:/callback`); `callback_result(Some(u), None) == Ok(u)`; `callback_result(None, Some(1))` (`CanceledLogin`) is `Cancelled`; any other code or neither is `CouldntOpen`. Fail.
- [ ] **Step 2:** Implement: on `dispatch2` main queue create `ASWebAuthenticationSession` (URL, scheme `moe.loaf.chat`, completion block sending `callback_result(..)` into a `tokio::sync::oneshot`), presentation provider returning `NSApplication.keyWindow` or the first window, `prefersEphemeralWebBrowserSession = false`, `start()` false → `CouldntOpen`. A guard owned by the future dispatches `cancel()` to the main queue on drop. Pass the tests.
- [ ] **Step 3:** Wire it into `main` in place of the placeholder. Add a temporary debug button on `Root` that calls `discover("loaf.moe")` then the first browser sign-in; run the app: the sheet opens on Kanidm from the unbundled binary; closing it logs `Cancelled`; quitting with the sheet up exits cleanly (Review Focus 5). **If the sheet refuses without a bundle, stop and ask Chris.** Remove the debug button.
- [ ] **Step 4:** `mise run check`; commit `feat(desktop): sign in through ASWebAuthenticationSession`.

### Task 3: Keychain `SecretStore`

**Files:**
- Create: `crates/loaf-desktop/src/platform/secret_store.rs`

**Interfaces:**
- Produces: `platform::secret_store::Keychain` (`impl SecretStore`, `fn new() -> Result<Keychain, SecretStoreError>`); `fn store_error(error: keyring_core::Error) -> SecretStoreError`; `fn status_error(code: i32, message: String) -> SecretStoreError` (pure).

- [ ] **Step 1:** Tests: `status_error(-128|-25293|-61|-25244, _) == Denied`; `-25308|-25291|-25294|-25295 → Unavailable`; `-34018 → Other { message }`; `store_error(NoStorageAccess(non-OSStatus))` is `Unavailable`; `store_error(BadEncoding(..))` is `Other`. Fail.
- [ ] **Step 2:** Implement: `Entry::new_in_store(store, "moe.loaf.chat", key)` per call on `spawn_blocking`; `get`'s `NoEntry` → `Ok(None)`, `delete`'s → `Ok(())`; `store_error` downcasts the `PlatformError` to `security_framework::base::Error` and calls `status_error(code, to_string)`. Pass.
- [ ] **Step 3:** Ignored-by-default test `round_trip_in_login_keychain` (`#[ignore]`, service `moe.loaf.chat.test`): set, get, delete, get is `None`. Run once with `--ignored` locally and note the result.
- [ ] **Step 4:** Wire into `main`; `mise run check`; commit `feat(desktop): keep the session in the macOS Keychain`.

### Task 4: Bridge commands and session entity

**Files:**
- Modify: `crates/loaf-desktop/src/bridge.rs`, `src/app.rs`
- Create: `crates/loaf-desktop/src/test_support.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces: `Bridge::run<T: Send + 'static>(&self, cx: &App, future: impl Future<Output = T> + Send + 'static) -> gpui::Task<Option<T>>` (`None` when the tokio task was aborted or panicked; dropping the `Task` aborts it through an `AbortOnDrop(JoinHandle<T>)`); `bridge::SessionModel { state: SessionState }` entity created by `Bridge::session_model(cx) -> Entity<SessionModel>`, fed from `core.session().state()` through a `tokio::sync::mpsc` channel. `test_support::{MemorySecrets, ScriptedBrowser, Homeserver}`: in-memory `SecretStore`; an `AuthBrowser` returning queued results; a `MatrixMockServer` wrapper with `offers_logins(flows)`, `offers_no_oauth()`, `accepts_password(user, password)`, `refuses_password(errcode, extra)`, `address()`; `fn test_bridge(cx, homeserver) -> Bridge` on a temp dir; `async fn eventually(cx, f)` polling with real-time sleeps up to 5 s (the Core work runs on tokio threads the GPUI test executor can't see).

- [ ] **Step 1:** Tests (`#[gpui::test]`): `run_returns_output`; `dropping_task_aborts` (a future that sets a flag after 200 ms never sets it once the `Task` is dropped); `session_model_follows_core` (password sign-in against `Homeserver` turns the model `SignedIn`; `sign_out` turns it `SignedOut`). Fail.
- [ ] **Step 2:** Implement; `Root` observes `SessionModel`. Pass.
- [ ] **Step 3:** `mise run check`; commit `feat(desktop): bridge Core commands and session state into GPUI`.

### Task 5: UI kit

**Files:**
- Create: `crates/loaf-desktop/src/ui/{button.rs,text_field.rs,spinner.rs,error_note.rs,brand_panel.rs,heading.rs}`

**Interfaces:**
- Produces: `Button::primary(id, label)`, `::secondary(id, label)`, `::link(id, label)` with `.disabled(bool)`, `.on_click(..)`; `TextField::new(state: &Entity<InputState>)` (`InputState` from gpui-component, `.masked(true)` for passwords); `Spinner::new()`; `ErrorNote::new(text)`; `BrandPanel::new()`; `Heading::new(lead, accent)` rendering "lead *accent*" (Lora, the accent word italic in red); every heading in the spec ends in its accent word.

- [ ] **Step 1:** One `#[gpui::test]` per component rendering it in a test window under both themes without panicking, and `button_disabled_ignores_click`. Fail.
- [ ] **Step 2:** Implement over gpui-component (`Button`, `Input`, `Spinner`) styled from `Theme`: red pill with glow, white pill with `primary-100` border, underlined link; 1.5 px field border turning accent with a 3 px 12 % ring on focus; error note `accent-100` fill, `accent-900` text, radius 10. Pass.
- [ ] **Step 3:** `mise run check`; commit `feat(desktop): loaf ui kit for the sign-in screens`.

### Task 6: Copy and prefill

**Files:**
- Create: `crates/loaf-desktop/src/features/sign_in/copy.rs`

**Interfaces:**
- Produces: `fn discover_error(name: &str, e: &DiscoverError) -> String`; `fn password_error(name: &str, e: &PasswordError) -> String`; `fn browser_error(name: &str, provider: &str, e: &BrowserError) -> Option<String>` (`None` for `Cancelled`); `fn unreachable_cause(u: &Unreachable) -> &'static str`; `fn lookup_host(text: &str) -> String`; `fn username_prefill(text: &str) -> Option<String>`.

- [ ] **Step 1:** Tests: one assertion per row of the spec's error table and cause lines, verbatim (e.g. `password_error("loaf.moe", &WrongPassword) == "that username and password don't match"`, `password_error("loaf.moe", &Account(ServerFull { admin_contact: "mailto:a@b".into() })) == "loaf.moe is full right now. contact mailto:a@b"`); `lookup_host(" @sam:matrix.org\n") == "matrix.org"`; `lookup_host("https://x.org/a") == "https://x.org/a"`; `username_prefill(" @sam:matrix.org\n") == Some("@sam:matrix.org")`; `username_prefill("sam") == None`. Fail.
- [ ] **Step 2:** Implement with `UserId::try_from(text).ok()` and `server_name()` / `to_string()`. Pass.
- [ ] **Step 3:** `mise run check`; commit `feat(desktop): sign-in copy for every Core error`.

### Task 7: Sign-in screen: discovery, choices, unreachable

**Files:**
- Create: `crates/loaf-desktop/src/features.rs`, `src/features/sign_in.rs` (entity + state), `src/features/sign_in/view.rs`
- Modify: `src/app.rs`

**Interfaces:**
- Consumes: `Bridge::run`, `copy::*`, `ui::*`, `Server`, `BrowserSignIn`, `PasswordSignIn`.
- Produces: `SignInScreen` entity, `fn new(window, cx) -> SignInScreen` (starts discovering `"loaf.moe"`); `enum Screen { Discovering { name: String, task: Task<..> }, Choose { server: Server, error: Option<String>, prefill: Option<String> }, Password { .. }, Browser { .. }, ServerEntry { .. }, Unreachable { name: String, cause: String }, NoWayIn { server: Server } }` (Tasks 8–10 fill their variants); `SignInScreen::screen(&self) -> &Screen` for tests; actions `retry`, `use_another_server`, `back_to_loaf`.

- [ ] **Step 1:** Tests over `Homeserver` (the screen built with that address in place of `"loaf.moe"` via `SignInScreen::discovering(address, ..)`): `opens_on_choose` (SSO with providers "GitHub","Kanidm" lists both in order, password link shown); `no_methods_is_no_way_in`; `unreachable_then_retry` (stopped server → `Unreachable` with "couldn't reach … check your connection?"; restart, `retry` → `Choose`). Fail.
- [ ] **Step 2:** Implement the state, transitions and views (layout B: `BrandPanel` 38 %, form max 340 px centred; "not on loaf.moe? use another server" only for loaf.moe). `Root` shows `SignInScreen` while `SignedOut`, recreating it on each switch to `SignedOut`. Pass.
- [ ] **Step 3:** Run the app; screenshot `Choose` for loaf.moe in light and dark.
- [ ] **Step 4:** `mise run check`; commit `feat(desktop): sign-in screen discovers loaf.moe and lists its ways in`.

### Task 8: Password and the rate-limit countdown

**Files:**
- Create: `crates/loaf-desktop/src/features/sign_in/password.rs`, `src/features/sign_in/countdown.rs`

**Interfaces:**
- Produces: `Screen::Password { server: Server, handle: Option<PasswordSignIn>, username: Entity<InputState>, password: Entity<InputState>, error: Option<String>, running: Option<Task<()>>, retry: Option<Countdown> }`; `Countdown` entity: `fn start(seconds: u64, cx) -> Entity<Countdown>`, `fn label(&self) -> Option<String>` ("try again in 24s" while above zero, `None` at zero; dropping it stops the timer).

- [ ] **Step 1:** Tests: `countdown_ticks` (advance the test clock 1 s steps: "try again in 3s" → "…2s" → "…1s" → `None`); `wrong_password_keeps_fields` (fields keep text, error "that username and password don't match", focus on password, handle back); `rate_limited_counts_down` (`M_LIMIT_EXCEEDED` with `retry_after_ms: 3000` → button label "try again in 3s", disabled); `editing_during_countdown_stays_disabled` (Review Focus 4); `running_disables_controls` (Review Focus 1: while the login request is held open by wiremock's delay, `sign_in` is disabled and a second press does nothing); `password_success_signs_in`; `empty_username_focuses_username`. Fail.
- [ ] **Step 2:** Implement (Enter submits; "back to <first browser method>" or "use another server"). Pass.
- [ ] **Step 3:** `mise run check`; commit `feat(desktop): password sign-in with the rate-limit countdown`.

### Task 9: Another server

**Files:**
- Create: `crates/loaf-desktop/src/features/sign_in/server_entry.rs`

**Interfaces:**
- Produces: `Screen::ServerEntry { field: Entity<InputState>, lookup: Lookup }`, `enum Lookup { Idle, Waiting(Task<()>), Looking { host: String, task: Task<()> }, Found { server: Server, prefill: Option<String> }, Failed(String) }`; debounce `const DEBOUNCE: Duration = 400 ms`.

- [ ] **Step 1:** Tests: `debounces_then_discovers` (typing three edits within 400 ms runs one discover, after the last edit); `user_id_prefills_username` (`@alice:<host>` → Found, continue → `Choose`, password form username `@alice:<host>`); `not_a_server_says_so` ("hello world" → "that doesn't look like a server"); `stale_lookup_is_dropped` (Review Focus 2: first host answers `/versions` after 2 s, second at once; final state is the second). Fail.
- [ ] **Step 2:** Implement: each edit replaces `lookup` with `Waiting(timer)`, dropping any earlier task; continue/Enter only with `Found`. Pass.
- [ ] **Step 3:** `mise run check`; commit `feat(desktop): discover another server by name, link or user id`.

### Task 10: Browser step

**Files:**
- Create: `crates/loaf-desktop/src/features/sign_in/browser.rs`

**Interfaces:**
- Produces: `Screen::Browser { server: Server, name: String, task: Task<()> }`; action `cancel`.

- [ ] **Step 1:** Tests with `ScriptedBrowser`: `browser_shows_finish` (state `Browser`, copy "sign in on <name>, then come back here"); `cancel_returns_to_choose` (no error; `ScriptedBrowser` sees its future dropped); `cancelled_result_returns_silently`; `declined_shows_error` ("sign-in was declined on <provider>"); `double_press_starts_one` (Review Focus 1); `sso_success_signs_in`. Fail.
- [ ] **Step 2:** Implement. Pass.
- [ ] **Step 3:** Run the app against loaf.moe: "continue with loaf.moe" opens the sheet over the window showing `Browser`; cancel in the sheet returns to `Choose`.
- [ ] **Step 4:** `mise run check`; commit `feat(desktop): finish in your browser`.

### Task 11: Signed-in placeholder and sign-out

**Files:**
- Create: `crates/loaf-desktop/src/features/signed_in.rs`
- Modify: `src/app.rs`

**Interfaces:**
- Produces: `SignedIn` view (`fn new(user: UserId, cx)`), action `sign_out` (button "signing out…", disabled, until `SignedOut`).

- [ ] **Step 1:** Tests: `restored_session_opens_signed_in` (a session in `MemorySecrets` from a prior sign-in → `Root` shows `SignedIn` first frame, no sign-in screen); `sign_out_returns_to_sign_in` (button disabled while running; then `SignInScreen` discovering). Fail.
- [ ] **Step 2:** Implement (mono "SIGNED IN", user id in Lora with `:server` in accent, "the rest of your loaf is still rising 🍞"). Pass.
- [ ] **Step 3:** `mise run check`; commit `feat(desktop): signed-in placeholder and sign-out`.

### Task 12: QA, specs, PR

- [ ] **Step 1:** `pgrep -fl "Loaf Chat"`; `mise run desktop`; screenshot light and dark: `Choose` (loaf.moe), `Password` with an error, `ServerEntry` looking up, `Browser`, rate-limit countdown (a server Chris names or the mock), `Unreachable` (network off or a bad host), signed-in. Fix what looks wrong.
- [ ] **Step 2:** Sync the spec with every departure made in Tasks 1–11 (crates `keyring-core` + `apple-native-keyring-store` in place of `keyring` 4, `unsafe_code = "deny"`, anything else); commit.
- [ ] **Step 3:** `mise run check` green. Move the Basecamp card to Code Review; push `feat/desktop-sign-in` (Chris approves the SSH fingerprint) and open the PR into `feat/core-build` with the screenshots, the card URL, and a "Linux and Windows, next" pointer. Never merge.
