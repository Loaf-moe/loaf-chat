# Sign-in and session: Desktop

Phase 1, step 2 of the rewrite (architecture spec, "Order of work"): the
GPUI app shell, the sign-in screens, and the desktop `SecretStore` and
`AuthBrowser`, on **macOS first**. Linux and Windows follow as a separate
piece of work (see "Linux and Windows, next"). It builds on the Core API in
`2026-11-22-sign-in-core-design.md`, which this step doesn't change.

Built from scratch. Only the Dart app's UI work and branding are borrowed:
its fonts and its lowercase, warm copy.

## Why

`loaf-desktop` is an empty `main`. This step makes it an app someone can
open and sign in with, starting on macOS. Every later desktop
feature is built inside the shell this step sets up.

## Goals

- Open on the right screen: signed in when a stored session restores,
  otherwise sign-in with loaf.moe already discovered.
- Sign in to any homeserver by browser (OAuth or SSO) or password, with
  every typed Core error shown in words a person can act on.
- Keep the session in the OS keychain.
- Make the browser step feel native: `ASWebAuthenticationSession`.

## Non-goals

| | Where it goes |
|---|---|
| The room list and anything after sign-in | Sync and the room list (phase 2); this step shows a signed-in placeholder |
| Vendoring the GPUI fork | Calls, the first feature that draws video |
| Window chrome, single instance, deep links | Later desktop features |
| Packaging, bundles, signing | Releases |
| Linux and Windows: their `SecretStore` and `AuthBrowser`, and building `loaf-desktop` in CI | "Linux and Windows, next", handed to the Linux agent |
| The rest of CI | Phase 1 step 4 |
| `SoftLoggedOut`, `SessionRevoked`, trust | Not in Core yet (sync) |

## Anti-goals

- A cancel button that doesn't stop anything, or an error with no way
  forward. Every failure face has a next action.
- A loopback listener on macOS. The native sheet is the mechanism there.
- Sign-in logic in the views. Views render the screen state; the state
  holds Core's handles and calls them.

## Constraints

- Rust only, and no `unsafe`: the workspace forbids `unsafe_code`. A
  platform API is reached through a crate that wraps it, searched for and
  vetted before any binding is written by hand. macOS's
  `ASWebAuthenticationSession` comes from `frust-auth-session`.
- The workspace lint policy (pedantic and restriction, no unwrap or panic
  outside tests), `mise run check` green, every runnable step a mise task.
- Core is used as it is on PR #28; no `loaf-core` changes.

## Approaches

**Where the tokio runtime lives.** Core calls `tokio::spawn`, so its
futures must run in a tokio runtime; GPUI's executor isn't one.

- **A · The desktop bridge holds the runtime (chosen).** `bridge/` builds
  one multi-thread runtime at startup, spawns each Core call on it and
  awaits the handle from GPUI's executor; dropping the GPUI task aborts the
  tokio task. Core stays as it is, and iOS gets the same from UniFFI's
  `async_runtime = "tokio"`.
- **B · Core owns the runtime,** as architecture §1 said: every public
  async fn spawns onto Core's runtime with abort-on-drop. It changes
  `loaf-core` under PR #28 for the benefit of desktop alone.
- Running tokio on GPUI's main thread was dropped: it blocks rendering.

Chris chose A at first. Core's own review then moved it to B (PR #28):
`Core::start` builds a runtime the core owns, and its futures can be
awaited on any executor. Chris then had the bridge's runtime dropped, so
desktop awaits Core's futures on GPUI's background executor.

**The macOS browser step.** `ASWebAuthenticationSession` (chosen by Chris)
over the loopback listener, per the native-first rule; Linux and Windows
have no native equivalent and use the loopback listener.

**Platforms and CI.** Building `loaf-desktop` on Linux in CI from the
start was weighed against leaving it out. Chris chose to get the app
working on macOS first and hand Linux (and Windows) to an agent on a Linux
machine. Until then `loaf-desktop` builds on Linux as an empty binary
(see "Mise and CI"), so CI is untouched.

**The look.** Three layouts were mocked: a white card on cream, a navy
brand panel beside the form, and a bare screen on cream. Chris chose the
navy panel, and approved the eight states below and their copy.

## The app

```
crates/loaf-desktop/
├─ src/main.rs           starts logging, then the app (startup.rs: Core, window)
├─ src/app.rs            the root view: routes session state to a screen
├─ src/bridge.rs         the running Core and the session entity
├─ src/ui/               theme tokens, fonts, components
├─ src/features/sign_in/ the sign-in screen state and its views
├─ src/features/signed_in.rs  the placeholder
├─ src/platform/         secret_store.rs, auth_browser.rs (macOS), loopback.rs (Linux)
└─ assets/fonts/         Lora, Outfit, IBM Plex Mono and their OFL texts
```

**Dependencies:** `gpui-component` 0.11 and the `gpui-pre` 0.3.14 snapshot
it pins (the fork, vendored later, is replayed onto this snapshot);
`loaf-core`; `tokio`; `keyring-core` 1.1 and `apple-native-keyring-store` 1.0 (the crates `keyring` 4 is built from), `security-framework` for the OSStatus and `objc2-security` for the names of its codes;
`frust-auth-session`, pinned to an exact version;
`tracing`, `tracing-subscriber`, `tracing-appender`; `url`.
GPUI's platform crate is `gpui-pre-platform` with `runtime_shaders` (the
build-time Metal compile isn't available here) and `font-kit` (without
it the macOS text system loads no fonts), as the PoC used.

**Startup.** Once the app has launched, it awaits `Core::start` with:
- `data_dir`: `~/Library/Application Support/moe.loaf.chat`. Logs go to
  `data_dir/logs`, rotated daily, through `tracing-appender`.
- `device_name`: `Loaf Chat on macOS`.
- the platform's `SecretStore` and `AuthBrowser`.

`Core::start` resolves after restore with no network, and the window
opens only then: no flash of the sign-in screen. If startup fails, the
window opens on a face naming what failed, with "try again": the data
folder couldn't be created (naming the path), the secret store couldn't
be opened ("couldn't open your keychain" on macOS, "couldn't reach the
Secret Service" on Linux, with the store's cause below), or the core's
runtime couldn't start. On quit, the app reports
`AppState::Background` so the core closes its store.

The app runs as a bundle, `moe.loaf.chat`
(`2026-12-08-desktop-polish-design.md`). Its data and keychain entries are
its own, so it never touches the installed Dart Loaf Chat's data.

**Window.** Default 960 × 620, minimum 760 × 520, titled "Loaf Chat".
The theme follows the system appearance (light and dark), switching live;
gpui-component's own theme is synced with it, so its inputs match.

## Bridge

The only code that calls Core.

- `Bridge` holds `Arc<Core>` and is a GPUI global.
- Views await Core's calls on GPUI's background executor
  (`cx.background_executor().spawn(..)`); the screen state owns the task,
  so dropping it drops the Core future (how "cancel" and leaving a screen
  work, as Core's spec says dropping a `sign_in` cancels it).
- The session observable becomes an entity, `ObservedSession`, holding the
  latest `SessionState`; a GPUI task awaits each new value, updates the
  entity and calls `cx.notify()`. The root view observes it.

## Screens

The root view shows the sign-in screen while `SignedOut` and the
placeholder while `SignedIn`. Switching to `SignedOut` (sign-out, an
unrefreshable token) builds a fresh sign-in screen, discovering loaf.moe.

**Layout.** The window splits: on the left (38%) a navy panel
(`primary-700`, the brand's soft red radial glow at its bottom-left) with
the cream "l." tile, "your crew is *waiting*" in Lora with the italic word
in `accent-300`, and "chat for friends & family 🍞"; on the right, cream,
the form, vertically centred, at most 340 px wide. In dark mode the right
side is `primary-900` with cream text; the panel stays. A form taller than
the window (a long restore error above the password form) scrolls in its pane with GPUI's own scrolling: it starts `space-3`
from the top and scrolls to `space-3` past its last button.

**Screen state.** One enum in the sign-in entity; the views render it.

| State | Shows |
|---|---|
| `Discovering { name }` | the heading, a spinner, "looking for <name>…" |
| `Choose { server, error }` | "Sign *in*" / "to <name>"; one button per `browser_sign_ins()` in Core's order, the first red, the rest white; "use a username and password" if `password_sign_in()`; "use another server" (or "not on loaf.moe? use another server" for loaf.moe) |
| `Password { server, handle, username, password, error, retry }` | "Sign *in*" / "to <name>"; the error, if any, above the fields; username and password fields; "sign in" (Enter submits); "back to <first browser method>" when there is one, else "use another server" |
| `Browser { server, name, task }` | spinner, "Finish in your *browser*", "sign in on <name>, then come back here", "cancel" |
| `ServerEntry { text, lookup }` | "Which *server*?" / "a name, a link, or your full @id"; the field; the lookup line under it; "continue"; "back to loaf.moe" |
| `Unreachable { name, cause }` | "Hmm, *no answer*" / "couldn't reach <name>. <cause line>"; "try again"; "use another server" |
| `NoWayIn { server }` | "can't sign in to <name> from loaf: it offers no way in loaf supports"; "use another server" |

The states are the approved mockups 1–7; the signed-in placeholder is 8.

**Rules.**

- **On open**, `Discovering { name: "loaf.moe" }` runs `discover`. A found
  server with methods is `Choose`; none is `NoWayIn`; `CouldntReach` is
  `Unreachable`.
- **Another server.** Typing in `ServerEntry` restarts a 400 ms debounce.
  When it fires, `discover(text)` runs (the previous lookup, if any, is
  dropped). The lookup line reads "looking for <host>…" (the host from
  `UserId::try_from(text).ok()` and `server_name()`, else the text), then
  "found <name>" with "continue" enabled, or the error's words.
  `NotAServer` reads "that doesn't look like a server" with no network.
  Enter or "continue" with a found server goes to `Choose` for it. When
  the text was a user id, the password form's username starts as that
  whole id (Matrix accepts a full id as `m.id.user`).
- **Browser.** A button starts the handle's `sign_in()` in
  `Browser`. "cancel" drops the task, which drops the `AuthBrowser`
  future: on Linux and Windows the listener closes, on macOS the sheet is
  cancelled. Cancel is honest at every point because Core cleans up a
  dropped sign-in. `Cancelled` (also the macOS sheet closed by the person)
  returns to `Choose` with no error. Any other `Failed { handle, error }`
  returns to `Choose` with the error shown above the buttons, the handle
  back in the server's list.
- **Password.** "sign in" runs `sign_in(username, password)`; while it
  runs, the fields and button are disabled and the button reads
  "signing in…" (no cancel: leaving is "back", which drops it). A failure
  keeps both fields, shows the error, and focuses the password field
  (the username for `Empty(Username)` and `InvalidUsername`).
- **Rate limit.** `RateLimited { retry_after }` starts a countdown owned by
  the view: the button reads "try again in <n>s", disabled, ticking each
  second from a GPUI timer, and returns to "sign in" at zero. Leaving the
  screen drops it.
- **Success** needs no screen of its own: Core publishes `SignedIn` and
  the root view switches.
- **A stored session that didn't restore.** When the sign-in screen's
  `SignedOut` has a `restore_error()`, a danger banner sits at the top of
  the form column, above the page's title, on every page (discovering,
  choose, browser, password, server entry, unreachable, no way in). It
  stands outside the page fade, so changing page doesn't fade it again,
  and it has no dismiss button. The screen observes `ObservedSession` and keeps
  the restore error the session last reported. It goes once a sign-in
  attempt starts, password or browser: core clears the restore error as the
  attempt starts and publishes `SignedOut` again, and the screen, seeing
  it changed, redraws without it. The stored
  session and its store stay as they are unless the attempt succeeds,
  which replaces them. The banner stays gone whether
  the attempt is refused, fails, is cancelled or succeeds. An attempt
  that returns before it starts (empty fields, another under way) leaves
  it. The `SignedOut` after a sign-out
  has no restore error, so the next sign-in screen shows none. With no
  restore error the column is the page alone.

**Signed-in placeholder.** A mono "SIGNED IN" label, the user id in Lora
with the server part in red, "the rest of your loaf is still rising 🍞",
and "sign out". Signing out can't be stopped, so the button reads
"signing out…" and is disabled until Core publishes `SignedOut`.

## Error copy

Lowercase, short, with the server or provider named. `<cause>` is the
`Unreachable` line: `Connect` "check your connection?", `Timeout` "it took
too long to answer.", `NotMatrix` "it isn't answering as a Matrix server.",
`Status { code }` "it answered with error <code>.".

| Error | Copy |
|---|---|
| `DiscoverError::NotAServer` | that doesn't look like a server |
| `DiscoverError::CouldntReach(u)` | couldn't reach <name>. <cause> |
| `DiscoverError::NotSignedOut`, `*::NotSignedOut` | you're already signed in |
| `*::Busy` | already signing in |
| `PasswordError::Empty(Username / Password / Both)` | enter your username / password / username and password |
| `WrongPassword` | that username and password don't match |
| `InvalidUsername` | that username isn't valid on <name> |
| `Account(Deactivated)` | this account has been deactivated |
| `Account(Locked)` | this account is locked. ask <name>'s admin |
| `Account(ServerFull { admin_contact })` | <name> is full right now. contact <admin_contact> |
| `RateLimited` | too many tries, so take a breather (and the countdown) |
| `Refused { code, message }` | <name> said no: <message> (<code>) |
| `CouldntReach(u)` | couldn't reach <name>. <cause> |
| `CouldntFinish(Sdk { message })` | couldn't set up this device: <message> |
| `CouldntFinish(SyncSetup(error))` | couldn't set up this device: <core's text for the error> |
| `CouldntFinish(Secrets(error))` | couldn't save your sign-in: <the store's cause, below> |
| `BrowserError::Cancelled` | (none; back to the choices) |
| `BrowserDidntOpen` | couldn't open your browser |
| `Declined` | sign-in was declined on <provider> |
| `RegistrationRefused` | <name> doesn't let loaf sign in through the browser (plus the password link when offered) |
| `ProviderDidntFinish` | <provider> didn't finish signing you in. try again? |

**Restore error banner.** Titled "couldn't restore your session"; the
body is the cause, in one sentence.

| `RestoreError` | Cause |
|---|---|
| `SecretStore(error)` | the store's cause, below |
| `SyncSetup(error)` | core's text for the error as a sentence: it already reads "couldn't set up sync on the account's store: …", so the first letter is capitalised and a full stop added |
| `Unreadable(cause)` | The saved session is unreadable: <core's text for the cause>. As in "The saved session is unreadable: the text is cut short at line 1, column 1." |
| `NoPassphrase` | The saved session's passphrase is missing. |
| `StoreWontOpen { message }` | The saved session wouldn't open: <message>. |
| `SessionRefused { message }` | core's text for the error as a sentence: "The Matrix store wouldn't take the stored session: <message>." |
| `KeysMissing` | The saved session's encryption keys are missing. |

The unreadable session's cause says how and where it failed to parse and
never quotes a stored value.

**The store's cause.** One clause per `SecretStoreError`, naming the
platform's store. A restore banner shows it as a sentence, a sign-in error
after "couldn't save your sign-in: ", the start failure as its detail.

| `SecretStoreError` | macOS | Linux |
|---|---|---|
| `NotRunning` | no keychain is available | no Secret Service is running (org.freedesktop.secrets) |
| `NoDefault` | there's no default keychain | the Secret Service has no default collection |
| `Locked` | your keychain is locked | the Secret Service's default collection is locked |
| `Denied` | keychain access was denied | the Secret Service's unlock prompt was dismissed |
| `PromptFailed` | the keychain's unlock prompt closed before it was answered | the Secret Service's unlock prompt closed before it was answered |
| `Other { message }` | your keychain failed: <message> | the Secret Service failed: <message> |

Every error face keeps a way forward: the form or buttons it sits above,
"try again", or "use another server".

## SecretStore

`platform/secret_store.rs`, one type over `keyring-core` with
`apple-native-keyring-store`'s Keychain store. Each platform's store and
the errors it maps are in a module of its own: `secret_store/macos.rs`
(the Keychain), `secret_store/linux.rs` (the Secret Service) and
`secret_store/windows.rs` (Credential Manager). Entries use the service `moe.loaf.chat` and
Core's keys (`session`, `store-passphrase`) as the account. Each call runs
on `spawn_blocking`.

- `get`: no entry is `Ok(None)`. `delete`: no entry is `Ok(())`.
- Errors map in one place, by the Keychain's OSStatus where the store
  error carries one: user cancelled (-128), auth failed (-25293), and
  another app's item (-61, -25244) → `Denied`; interaction not allowed
  (-25308, a locked keychain) → `Locked`; not available (-25291) →
  `NotRunning`; no such keychain (-25294) → `NoDefault`; anything else,
  an invalid keychain (-25295) included → `Other { message }` in the
  platform's words. A storage-access error with no OSStatus is `Locked`.
- On Linux the Secret Service's errors map the same way: no service on
  the bus (secret-service's `Unavailable`, or the bus's `ServiceUnknown`)
  → `NotRunning`; no `default` alias (`NoResult`) → `NoDefault`; `Locked`
  → `Locked`; a dismissed prompt → `Denied`; a prompt cut off
  (`PromptDisconnected`) → `PromptFailed`.

## AuthBrowser

- `redirect_uri()` is `moe.loaf.chat:/callback`, the Apple redirect Core
  already registers.
- `authenticate(url)` starts a `frust-auth-session` session with callback
  scheme `moe.loaf.chat`. The crate presents the sheet over the app's key
  window (else its first window), not ephemeral, so a Kanidm sign-in
  already in Safari carries over. Its callback URL is the result, its
  `Cancelled` is `Cancelled`, and every error is `CouldntOpen`.
- The sign-in page must be `https`; the crate refuses any other scheme,
  which arrives as `CouldntOpen`.
- A drop guard on the future cancels the session, which closes the sheet.
- Builder's first task: confirm the sheet works from the unbundled binary
  `mise run desktop` starts. If it needs a bundle, stop and bring it to
  Chris: a bundle id is a release and data decision.

## UI kit

`ui/` holds what this step's screens use, and nothing more: the colour,
radius, shadow and type tokens from the loaf.moe design system (light and
dark), the three embedded font families, and these components over
gpui-component: `Button` (primary red pill with the accent glow,
secondary white pill, text link), `TextField` (1.5 px border, red focus
ring), `Spinner`, `ErrorNote`, `BrandPanel`, `Heading` (Lora with one
italic accent word). Feature code uses only these.

## Mise and CI

`mise run desktop` runs the app (`cargo run -p loaf-desktop`).

`loaf-desktop` is built for macOS and Linux. Shared dependencies sit under
`[target.'cfg(any(target_os = "macos", target_os = "linux"))'.dependencies]`,
each OS's own under its target table, and `lib.rs` gates its modules the
same way (`main.rs` only calls `loaf_desktop::run`), so on Windows the crate
builds as an empty library and binary. CI's Linux job runs
`mise run linux-deps` (GPUI's system libraries) before building. Locally,
`mise run check` covers all of it.

## Tests

Unit tests, at the bottom of their modules:

- **Messages:** a wrong password names the id as the server reads it.
- **Server entry:** the lookup line for names, URLs and user ids.
- **Prefill:** a user id gives the host for the lookup line and the whole
  id as the username; anything else leaves the username empty.
- **Countdown:** reads "try again in <n>s", ticks down each second on
  GPUI's test clock, returns to "sign in" at zero, stops when dropped.
- **SecretStore:** the `keyring::Error` mapping, each case.
- **UI kit:** renders light and dark; a disabled button ignores clicks.

Integration tests in `crates/loaf-desktop/tests/integration/`, through the
library's public API only: a `Bridge` on loaf-core's fakes (its
`test-support` feature) and a wiremock homeserver, opened with `init` and
`open_window` as `run` does. They read the screen by its debug labels
(`button <label>`, `field <name>: <text>`, `error: <words>`,
`subtitle <text>`, `lookup <line>`), never the views' state: open shows the
server's ways in; an unreachable server offers "try again", which
rediscovers; a server with no methods says so; typing a server looks it up
once typing pauses; a wrong password keeps the fields, focuses the
password and shows the error; a rate limit shows the countdown; a browser
sign-in shows "cancel", which goes back and closes the sheet; success
shows the placeholder; sign-out returns to sign-in; a secret store that
errors on launch shows the restore banner above the title, and it stays on
the server entry page and the password form; an unreadable stored session
shows its banner; a first launch, and a sign-in screen after
signing in and out, show no banner; the banner is there before a refused
password, a cancelled, closed or failed browser sign-in, and gone after
it; submitting empty fields leaves it; at the window's smallest size, with
a `SyncSetup` error, the banner, title, fields and buttons of the password
form sit inside the window without scrolling; with a long
`SecretStoreError::Other` message, the column starts `space-3` from the
window's top and scrolls until "back" ends `space-3` above its bottom; a column that fits sits in
the middle of the window. A found user id
filling the username is covered by the prefill unit test only: a user id
is looked up over https, which the mock homeserver doesn't serve.

## Linux and Windows, next

Handed to the agent on a Linux machine as its own PR once this one is
reviewed. Decided already, so the brief can carry it:

- `SecretStore`: `keyring-core` with the zbus Secret Service store (Linux)
  and the Windows Credential Manager store, with the error mapping under
  SecretStore above.
- `AuthBrowser`: the system browser plus a loopback listener, both from
  `frust-auth-session`'s `LoopbackSession`:
  - `redirect_uri()` binds a session on `127.0.0.1:0`, keeps it, and
    returns `http://127.0.0.1:<port>/callback/<secret>`, the secret 32
    random alphanumerics fresh for each call. Any local process or web page
    can reach the port and an SSO callback has no `state`, so only that
    path is the callback. A second call closes the first listener and
    binds another. A bind failure is `CouldntOpen`.
  - `authenticate(url)` takes the session (none bound is `CouldntOpen`)
    and starts it: the crate opens `url` with `xdg-open` and serves the
    listener. A `GET /callback/<secret>?…` whose `Host` is the listener's
    own address, and which a browser marks as a page navigation, answers
    with the crate's plain page, "Sign-in complete. You can close this tab
    and return to the app.", and resolves with the full callback URL. Any
    other request gets a 404 or 400 and the listener keeps waiting.
    Connections are served one at a time, each with 2 s to send its
    request.
  - The sign-in page must be `https`. The listener waits one hour, the
    longest the crate allows, then fails with `CouldntOpen`.
  - Dropping the future closes the port.
  - The loopback can't see the tab closing, so it never reports
    `Cancelled`: the person cancels in the app.
- `data_dir` and `device_name` per OS (`$XDG_DATA_HOME`, `%APPDATA%`;
  `Loaf Chat on Linux` / `on Windows`).
- CI: the `target_os = "macos"` gates come off; a `mise run linux-deps`
  task apt-installs GPUI's build packages (xkbcommon and its X11 part,
  which brings in xcb; wayland; fontconfig; freetype; Vulkan is loaded at
  run time, so it needs none) and the job calls it before building; its timeout covers a cold build, and cold and cached times are measured
  against the 5-minute budget.
- Tests: the redirect is a loopback URL with a 32-character secret; a
  second redirect has its own secret and port and closes the first;
  nothing bound, or a page that isn't `https`, is `CouldntOpen`. The
  listener's own behaviour is the crate's to test: starting a session
  opens the real browser, which a test must not do.

## Left to the builder

The module layout below `features/sign_in/`, gpui-component's exact
widgets under the `ui/` components, the GPUI platform crate features,
font registration (the families ship as variable fonts; if GPUI can't
select weights from them, static instances of the weights used go in
instead), and spinner animation.
